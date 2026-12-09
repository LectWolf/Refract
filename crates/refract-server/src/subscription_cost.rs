use chrono::{DateTime, Months, Utc};
use refract_upstream::BalanceProbeResult;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SubscriptionCost {
    pub id: Uuid,
    pub account_id: String,
    pub account_name: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub amount_nano_cny: i64,
    pub total_credits: f64,
    pub used_credits: f64,
    pub sync_monthly: bool,
    #[serde(default)]
    pub time_prorated: bool,
    pub closed_at: Option<DateTime<Utc>>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SubscriptionCostPlan {
    pub amount_nano_cny: i64,
    pub auto_renew: bool,
}

pub(crate) fn valid_amount(amount: i64) -> bool {
    (1..=9_000_000_000_000_000).contains(&amount)
}

pub(crate) fn monthly_window(
    result: &BalanceProbeResult,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
) -> Option<&refract_upstream::probe::BalanceQuotaWindow> {
    if result.window_error.is_some() {
        return None;
    }
    result.windows.iter().find(|window| {
        window.period == "monthly"
            && window.limit.is_finite()
            && window.limit > 0.0
            && window.used.is_finite()
            && window.used >= 0.0
            && window
                .resets_at
                .is_some_and(|reset| (reset - ends_at).num_seconds().abs() <= 60)
            && window
                .starts_at
                .is_none_or(|start| (start - starts_at).num_seconds().abs() <= 60)
    })
}

pub(crate) fn new_period(
    account_id: &str,
    account_name: &str,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    amount_nano_cny: i64,
    balance: Option<&BalanceProbeResult>,
) -> SubscriptionCost {
    let window = balance.and_then(|result| monthly_window(result, starts_at, ends_at));
    SubscriptionCost {
        id: Uuid::now_v7(),
        account_id: account_id.into(),
        account_name: account_name.into(),
        starts_at,
        ends_at,
        amount_nano_cny,
        total_credits: window.map_or(1.0, |w| w.limit),
        used_credits: window.map_or(0.0, |w| w.used.min(w.limit)),
        sync_monthly: window.is_some(),
        time_prorated: window.is_none(),
        closed_at: None,
        note: String::new(),
    }
}

pub(crate) fn observed_period(
    balance: Option<&BalanceProbeResult>,
    oauth_expires: Option<DateTime<Utc>>,
) -> Option<(Option<DateTime<Utc>>, DateTime<Utc>)> {
    let ends_at = balance
        .and_then(|result| result.subscription_period_end)
        .or(oauth_expires)?;
    let starts_at = balance
        .filter(|result| result.window_error.is_none())
        .and_then(|result| {
            result
                .windows
                .iter()
                .find(|w| w.period == "monthly" && w.resets_at == Some(ends_at))?
                .starts_at
        });
    Some((starts_at, ends_at))
}

pub(crate) fn sync_periods(
    bills: &mut Vec<SubscriptionCost>,
    account_id: &str,
    account_name: &str,
    plan: Option<&SubscriptionCostPlan>,
    balance: Option<&BalanceProbeResult>,
    oauth_expires: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) {
    let expires = balance
        .and_then(|result| {
            result
                .subscription_expires_at
                .or(result.subscription_period_end.filter(|end| *end <= now))
        })
        .or(oauth_expires);
    let mut last_end = None;
    for bill in bills
        .iter_mut()
        .filter(|bill| bill.account_id == account_id)
    {
        if let Some(balance) = balance {
            bill.account_usage(balance, now);
        }
        if let Some(at) =
            expires.filter(|at| *at <= now && *at > bill.starts_at && *at < bill.ends_at)
        {
            bill.close(at);
        }
        let coverage_end = bill.coverage_end();
        last_end = Some(last_end.map_or(coverage_end, |previous: DateTime<Utc>| {
            previous.max(coverage_end)
        }));
    }
    let Some(plan) = plan.filter(|plan| plan.auto_renew) else {
        return;
    };
    let Some((start, end)) = observed_period(balance, oauth_expires) else {
        return;
    };
    let Some(previous_end) = last_end else {
        return;
    };
    if end <= now
        || (end - previous_end).num_seconds() <= 60
        || expires.is_some_and(|at| at <= now || at < end)
    {
        return;
    }
    let Some(inferred_start) = start.or_else(|| end.checked_sub_months(Months::new(1))) else {
        return;
    };
    let start = inferred_start.max(previous_end);
    if start > now || start >= end {
        return;
    }
    if bills
        .iter()
        .any(|bill| bill.account_id == account_id && (end - bill.ends_at).num_seconds().abs() <= 60)
    {
        return;
    }
    bills.push(new_period(
        account_id,
        account_name,
        start,
        end,
        plan.amount_nano_cny,
        balance,
    ));
}

impl SubscriptionCost {
    pub fn account_usage(&mut self, result: &BalanceProbeResult, now: DateTime<Utc>) {
        if !self.sync_monthly
            || self.closed_at.is_some()
            || now < self.starts_at
            || now >= self.ends_at
            || result.window_error.is_some()
        {
            return;
        }
        if let Some(window) = monthly_window(result, self.starts_at, self.ends_at) {
            let consumed = (window.used / window.limit).clamp(0.0, 1.0) * self.total_credits;
            self.used_credits = self.used_credits.max(consumed);
        }
    }

    pub fn close(&mut self, now: DateTime<Utc>) {
        if now < self.ends_at {
            self.closed_at = Some(self.closed_at.map_or(now, |at| at.min(now)));
        }
    }

    pub fn coverage_end(&self) -> DateTime<Utc> {
        self.closed_at.unwrap_or(self.ends_at).min(self.ends_at)
    }

    fn used_cost(&self, now: DateTime<Utc>) -> i64 {
        let stop = self.coverage_end();
        let fraction = if self.time_prorated {
            let span = (self.ends_at - self.starts_at).num_milliseconds().max(1);
            ((now.min(stop) - self.starts_at).num_milliseconds() as f64 / span as f64)
                .clamp(0.0, 1.0)
        } else {
            self.used_credits / self.total_credits
        };
        (self.amount_nano_cny as f64 * fraction).round() as i64
    }

    pub fn accrued_cost(&self, from: DateTime<Utc>, to: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
        let stop = self.coverage_end();
        let through = now.min(stop);
        let used = self.used_cost(now);
        let accrued = |at: DateTime<Utc>| {
            let elapsed = (at.min(through) - self.starts_at).num_milliseconds().max(0);
            let span = (through - self.starts_at).num_milliseconds();
            if span <= 0 {
                return 0;
            }
            // Upstream reports cumulative credits. Spread their current cost over observed time.
            (i128::from(used) * i128::from(elapsed) / i128::from(span)) as i64
        };
        let idle = if stop <= now && from <= stop && stop < to { self.amount_nano_cny - used } else { 0 };
        accrued(to) - accrued(from) + idle
    }

    pub fn view(&self, now: DateTime<Utc>, account_deleted: bool) -> Value {
        let stop = self.coverage_end();
        let settled = now >= stop || account_deleted;
        let used = self.used_cost(now);
        let remaining = self.amount_nano_cny - used;
        let mut view = json!(self);
        view["account_deleted"] = json!(account_deleted);
        view["settled"] = json!(settled);
        view["settled_at"] = json!(settled.then_some(stop));
        view["used_nano_cny"] = json!(used);
        view["idle_nano_cny"] = json!(if settled { remaining } else { 0 });
        view["remaining_nano_cny"] = json!(if settled { 0 } else { remaining });
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(date: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(&format!("{date}T00:00:00Z"))
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn overview_allocates_consumption_and_settles_unused_cost_once() {
        let start = at("2026-12-01");
        let close = at("2026-12-11");
        let now = at("2026-12-12");
        let mut bill = new_period("channel", "Channel", start, at("2026-12-31"), 30_000_000_000, None);
        assert_eq!(bill.accrued_cost(start, close, close), 10_000_000_000);
        bill.close(close);
        assert_eq!(bill.accrued_cost(at("2026-12-10"), close, now), 1_000_000_000);
        assert_eq!(bill.accrued_cost(close, now, now), 20_000_000_000);
        assert_eq!(bill.accrued_cost(start, now, now), bill.amount_nano_cny);
        assert_eq!(bill.accrued_cost(now, at("2026-12-13"), now), 0);
    }

    #[test]
    fn waits_for_renewal_and_preserves_a_gap() {
        let plan = SubscriptionCostPlan {
            amount_nano_cny: 100_000_000_000,
            auto_renew: true,
        };
        let previous_end = at("2026-12-30");
        let mut bills = vec![new_period(
            "channel",
            "Channel",
            at("2026-11-30"),
            previous_end,
            plan.amount_nano_cny,
            None,
        )];
        sync_periods(
            &mut bills,
            "channel",
            "Channel",
            Some(&plan),
            None,
            Some(previous_end),
            at("2027-01-02"),
        );
        assert_eq!(bills.len(), 1);
        assert_eq!(
            bills[0].view(at("2027-01-02"), false)["settled_at"],
            json!(previous_end)
        );

        let renewed_until = at("2027-02-04");
        for _ in 0..2 {
            sync_periods(
                &mut bills,
                "channel",
                "Channel",
                Some(&plan),
                None,
                Some(renewed_until),
                at("2027-01-05"),
            );
        }
        assert_eq!(bills.len(), 2);
        assert_eq!(bills[1].starts_at, at("2027-01-04"));
        assert_eq!(bills[1].ends_at, renewed_until);
    }

    #[test]
    fn early_expiry_settles_the_time_remaining_on_that_date() {
        let mut bills = vec![new_period(
            "channel",
            "Channel",
            at("2026-11-30"),
            at("2026-12-30"),
            120_000_000_000,
            None,
        )];
        let expires_at = at("2026-12-10");
        sync_periods(
            &mut bills,
            "channel",
            "Channel",
            None,
            None,
            Some(expires_at),
            at("2026-12-12"),
        );
        let view = bills[0].view(at("2026-12-13"), false);
        assert_eq!(view["settled_at"], json!(expires_at));
        assert_eq!(view["used_nano_cny"], 40_000_000_000_i64);
        assert_eq!(view["idle_nano_cny"], 80_000_000_000_i64);
    }

    #[test]
    fn renews_from_the_confirmed_monthly_quota_window() {
        let mut bills = vec![new_period(
            "channel",
            "Channel",
            at("2026-11-30"),
            at("2026-12-30"),
            70_000_000_000,
            None,
        )];
        let plan = SubscriptionCostPlan {
            amount_nano_cny: 70_000_000_000,
            auto_renew: true,
        };
        let result: BalanceProbeResult = serde_json::from_value(json!({
            "subscription_period_end": at("2027-02-04"), "raw": {},
            "windows": [{"period": "monthly", "starts_at": at("2027-01-04"), "resets_at": at("2027-02-04"), "used": 7.0, "limit": 70.0}]
        })).unwrap();
        sync_periods(
            &mut bills,
            "channel",
            "Channel",
            Some(&plan),
            Some(&result),
            None,
            at("2027-01-05"),
        );
        let bill = &mut bills[1];
        assert_eq!(bill.starts_at, at("2027-01-04"));
        assert!(bill.sync_monthly && !bill.time_prorated);
        assert_eq!(bill.used_credits, 7.0);
        bill.close(at("2027-01-06"));
        assert_eq!(
            bill.view(at("2027-01-07"), true)["idle_nano_cny"],
            63_000_000_000_i64
        );
    }

    #[test]
    fn separates_unused_budget_from_idle_cost() {
        let now = Utc::now();
        let mut bill = SubscriptionCost {
            id: Uuid::now_v7(),
            account_id: "account".into(),
            account_name: "Account".into(),
            starts_at: now - chrono::Duration::days(1),
            ends_at: now + chrono::Duration::days(29),
            amount_nano_cny: 100_000_000_000,
            total_credits: 1000.0,
            used_credits: 250.0,
            sync_monthly: false,
            time_prorated: false,
            closed_at: None,
            note: String::new(),
        };
        let active = bill.view(now, false);
        assert_eq!(active["used_nano_cny"], 25_000_000_000_i64);
        assert_eq!(active["remaining_nano_cny"], 75_000_000_000_i64);
        assert_eq!(active["idle_nano_cny"], 0);
        let removed = bill.view(now, true);
        assert_eq!(removed["used_nano_cny"], 25_000_000_000_i64);
        assert_eq!(removed["idle_nano_cny"], 75_000_000_000_i64);
        bill.used_credits = 1000.0;
        let exhausted = bill.view(now, false);
        assert_eq!(exhausted["used_nano_cny"], bill.amount_nano_cny);
        assert_eq!(exhausted["idle_nano_cny"], 0);
    }
}
