use chrono::{DateTime, Utc};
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
    pub closed_at: Option<DateTime<Utc>>,
    pub note: String,
}

impl SubscriptionCost {
    pub fn account_usage(&mut self, result: &BalanceProbeResult, now: DateTime<Utc>) {
        if !self.sync_monthly || self.closed_at.is_some() || now < self.starts_at
            || now >= self.ends_at || result.window_error.is_some()
        {
            return;
        }
        if let Some(window) = result.windows.iter().find(|window|
            window.period == "monthly" && window.limit.is_finite() && window.limit > 0.0
            && window.used.is_finite() && window.used >= 0.0
            && window.resets_at.is_some_and(|reset| (reset - self.ends_at).num_seconds().abs() <= 60)
            && window.starts_at.is_none_or(|start| (start - self.starts_at).num_seconds().abs() <= 60)
        ) {
            let consumed = (window.used / window.limit).clamp(0.0, 1.0) * self.total_credits;
            self.used_credits = self.used_credits.max(consumed);
        }
    }

    pub fn view(&self, now: DateTime<Utc>, account_deleted: bool) -> Value {
        let used = (self.amount_nano_cny as f64 * (self.used_credits / self.total_credits))
            .round() as i64;
        let remaining = self.amount_nano_cny - used;
        let settled = self.closed_at.is_some() || now >= self.ends_at || account_deleted;
        let mut view = json!(self);
        view["account_deleted"] = json!(account_deleted);
        view["settled"] = json!(settled);
        view["used_nano_cny"] = json!(used);
        view["idle_nano_cny"] = json!(if settled { remaining } else { 0 });
        view["remaining_nano_cny"] = json!(if settled { 0 } else { remaining });
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_unused_budget_from_idle_cost() {
        let now = Utc::now();
        let mut bill = SubscriptionCost {
            id: Uuid::now_v7(), account_id: "account".into(), account_name: "Account".into(),
            starts_at: now - chrono::Duration::days(1), ends_at: now + chrono::Duration::days(29),
            amount_nano_cny: 100_000_000_000, total_credits: 1000.0, used_credits: 250.0,
            sync_monthly: false, closed_at: None, note: String::new(),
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
