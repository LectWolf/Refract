use std::{
    collections::{HashMap, HashSet},
};

use chrono::{DateTime, Days, FixedOffset, NaiveDate, Utc};
use refract_ir::{CanonicalError, EndpointKind, ErrorKind};
use refract_store::RequestChargeEvent;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::state::{AppState, LocalRuntimeRecords, TenantRecord};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct RewardSettings {
    pub enabled: bool,
    pub group_id: Option<Uuid>,
    #[serde(rename = "model", skip_serializing)]
    legacy_model: Option<String>,
    pub models: Vec<String>,
    pub starts_on: Option<NaiveDate>,
    pub qualifying_requests: u32,
    pub daily_tokens: u64,
    pub daily_requests: Option<u32>,
    pub invite_tokens: u64,
}

impl Default for RewardSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            group_id: None,
            legacy_model: None,
            models: Vec::new(),
            starts_on: None,
            qualifying_requests: 1,
            daily_tokens: 10_000_000,
            daily_requests: None,
            invite_tokens: 20_000_000,
        }
    }
}

fn offset() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).unwrap()
}

fn today(now: DateTime<Utc>) -> NaiveDate {
    now.with_timezone(&offset()).date_naive()
}

fn day_start(day: NaiveDate) -> DateTime<Utc> {
    day.and_time(chrono::NaiveTime::MIN)
        .and_local_timezone(offset())
        .unwrap()
        .with_timezone(&Utc)
}

impl RewardSettings {
    pub(crate) fn models(&self) -> &[String] {
        if self.models.is_empty() {
            self.legacy_model.as_slice()
        } else {
            &self.models
        }
    }

    pub(crate) fn normalize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.models = self
            .models()
            .iter()
            .map(|model| model.trim().to_owned())
            .filter(|model| seen.insert(model.clone()))
            .collect();
        self.legacy_model = None;
    }

    pub(crate) fn active(&self, now: DateTime<Utc>) -> bool {
        self.enabled && self.starts_on.is_none_or(|start| today(now) >= start)
    }

    fn period(&self, now: DateTime<Utc>) -> Option<Value> {
        let start = self.starts_on?;
        let week = ((today(now) - start).num_days().max(0) / 7) as u64;
        let starts_on = start.checked_add_days(Days::new(week * 7))?;
        let ends_on = starts_on.checked_add_days(Days::new(6))?;
        Some(json!({ "number": week + 1, "starts_on": starts_on, "ends_on": ends_on }))
    }

    pub(crate) fn validate(&self, state: &AppState) -> Result<(), CanonicalError> {
        if self
            .daily_requests
            .is_some_and(|limit| !(1..=10_000).contains(&limit))
            || self.qualifying_requests > 1000
            || !(1..=1_000_000_000_000).contains(&self.daily_tokens)
            || self.invite_tokens > 1_000_000_000_000
            || self.models().len() > 100
        {
            return Err(CanonicalError::bad_request("签到参数超出有效范围"));
        }
        if self.models().iter().any(|model| {
            model.is_empty()
                || model.len() > 128
                || model.contains('*')
                || model
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch.is_control())
        }) {
            return Err(CanonicalError::bad_request("请填写一个明确的模型 ID"));
        }
        if self.enabled {
            if self.starts_on.is_none() {
                return Err(CanonicalError::bad_request("请设置签到开始日期"));
            }
            let group = self
                .group_id
                .and_then(|id| state.router.group(&id.to_string()));
            if self.models().is_empty()
                || !group.is_some_and(|group| {
                    group.enabled
                        && self.models().iter().all(|model| {
                            group.supports_model(model) && allows_reward_model(&group, model)
                        })
                })
            {
                return Err(CanonicalError::bad_request(
                    "请选择启用的分组和分组内可用于签到的模型",
                ));
            }
        }
        Ok(())
    }
}

pub(crate) fn allows_reward_model(group: &refract_router::GroupConfig, model: &str) -> bool {
    let is_image = |id: &str| EndpointKind::infer_model_kind(id.rsplit('/').next().unwrap_or(id)) == Some(EndpointKind::Image);
    if is_image(model) || group.mapped_model(model).is_some_and(is_image) {
        return false;
    }
    [
        EndpointKind::Chat,
        EndpointKind::Responses,
        EndpointKind::Messages,
        EndpointKind::Gemini,
        EndpointKind::Embeddings,
    ]
    .into_iter()
    .any(|endpoint| group.allows_endpoint(model, endpoint))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct RewardWallet {
    #[serde(default)]
    pub(crate) qq_binding: Option<crate::qq_rewards::Binding>,
    day: Option<NaiveDate>,
    daily_remaining: u64,
    #[serde(default)]
    daily_token_limit: Option<u64>,
    daily_used_requests: u32,
    #[serde(default)]
    daily_limit: Option<u32>,
    invite_remaining: u64,
    invites: HashMap<Uuid, InviteReward>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct InviteReward {
    name: String,
    tokens: u64,
    granted_at: DateTime<Utc>,
}

impl RewardWallet {
    fn daily_available(&self, now: DateTime<Utc>) -> u64 {
        if self.day == Some(today(now)) && self.daily_limit.is_none_or(|limit| self.daily_used_requests < limit) {
            self.daily_remaining
        } else {
            0
        }
    }
}

fn eligible(records: &LocalRuntimeRecords, group: Uuid, model: &str) -> bool {
    let settings = &records.site_settings.rewards;
    settings.group_id == Some(group) && settings.models().iter().any(|allowed| allowed == model)
}

pub(crate) fn is_reward_usage(event: &RequestChargeEvent, legacy_keys: &HashSet<Uuid>) -> bool {
    event.cost.reward_tokens > 0 || event.cost.group_multiplier_bps == 0 && legacy_keys.contains(&event.api_key_id)
}

pub(crate) fn grant_invite(
    records: &mut LocalRuntimeRecords,
    inviter: Uuid,
    invitee: &TenantRecord,
) {
    let settings = &records.site_settings.rewards;
    if !settings.active(invitee.created_at)
        || settings.invite_tokens == 0
        || inviter == invitee.id
        || invitee.invited_by != Some(inviter)
    {
        return;
    }
    let wallet = records.reward_wallets.entry(inviter).or_default();
    if let std::collections::hash_map::Entry::Vacant(entry) = wallet.invites.entry(invitee.id) {
        entry.insert(InviteReward {
            name: invitee.username.clone(),
            tokens: settings.invite_tokens,
            granted_at: invitee.created_at,
        });
        wallet.invite_remaining = wallet
            .invite_remaining
            .saturating_add(settings.invite_tokens);
    }
}

pub(crate) fn available_group(records: &LocalRuntimeRecords) -> Result<&refract_router::GroupConfig, CanonicalError> {
    let group_id = records.site_settings.rewards.group_id.map(|id| id.to_string());
    let group = group_id.as_ref().and_then(|id| records.groups.iter().find(|group| &group.id == id));
    let message = match group {
        Some(group) if group.enabled => return Ok(group),
        Some(_) => "签到分组已停用",
        None if group_id.as_ref().is_some_and(|id| records.deleted_groups.contains_key(id)) => "签到分组已删除",
        None => "签到分组当前不可用",
    };
    Err(CanonicalError::new(ErrorKind::Forbidden, 403, message))
}

pub(crate) fn view(
    records: &LocalRuntimeRecords,
    tenant: Uuid,
    qualified: u32,
    now: DateTime<Utc>,
) -> Value {
    let settings = &records.site_settings.rewards;
    let wallet = records.reward_wallets.get(&tenant);
    let claimed = wallet.is_some_and(|wallet| wallet.day == Some(today(now)));
    let group_id = settings.group_id.map(|id| id.to_string());
    let group = group_id.as_ref().and_then(|id| records.groups.iter().find(|group| &group.id == id));
    let deleted = group_id.as_ref().and_then(|id| records.deleted_groups.get(id));
    let group_status = match group {
        Some(group) if group.enabled => "enabled",
        Some(_) => "disabled",
        None if deleted.is_some() => "deleted",
        None => "unavailable",
    };
    let active = settings.active(now);
    let daily = wallet.filter(|_| claimed);
    let key = records
        .api_keys
        .values()
        .find(|key| key.tenant_id == tenant && key.reward_key && !key.deleted);
    let aff = records.tenants.get(&tenant)
        .filter(|_| records.site_settings.aff_enabled)
        .map(|user| {
            if user.aff_code.is_empty() {
                crate::state::generate_aff_code(user.id)
            } else {
                user.aff_code.clone()
            }
        });
    let mut invites = wallet
        .into_iter()
        .flat_map(|wallet| wallet.invites.iter())
        .collect::<Vec<_>>();
    invites.sort_by_key(|(id, entry)| std::cmp::Reverse((entry.granted_at, **id)));
    let invite_tokens_earned = invites
        .iter()
        .fold(0u64, |total, (_, row)| total.saturating_add(row.tokens));
    json!({
        "qq": crate::qq_rewards::user_view(records, tenant),
        "settings": settings, "active": active, "claimed": claimed, "period": settings.period(now),
        "qualified_requests": qualified,
        "daily_remaining": daily.map_or(0, |wallet| wallet.daily_remaining),
        "daily_tokens_total": daily.and_then(|wallet| wallet.daily_token_limit),
        "daily_requests_total": daily.and_then(|wallet| wallet.daily_limit),
        "daily_requests_remaining": daily.and_then(|wallet| wallet.daily_limit.map(|limit| limit.saturating_sub(wallet.daily_used_requests))),
        "invite_remaining": wallet.map_or(0, |wallet| wallet.invite_remaining),
        "invite_count": invites.len(),
        "invite_tokens_earned": invite_tokens_earned,
        "invites": invites.iter().map(|(id, row)| json!({"id":id,"name":row.name,"tokens":row.tokens,"granted_at":row.granted_at})).collect::<Vec<_>>(),
        "key_id": key.map(|key| key.id), "key_prefix": key.map(|key| &key.key_prefix),
        "raw_key": key.and_then(|key| key.raw_key.as_deref()),
        "aff_code": aff, "primary_api_url": records.site_settings.primary_api_url,
        "group_name": group.or(deleted).map(|group| &group.name),
        "group_status": group_status,
    })
}

pub(crate) fn reminder(
    records: &LocalRuntimeRecords,
    tenant: Uuid,
    qualified: u32,
    now: DateTime<Utc>,
) -> Option<Value> {
    let settings = &records.site_settings.rewards;
    let day = today(now);
    (settings.active(now) && available_group(records).is_ok() && crate::qq_rewards::may_claim(records, tenant)
        && qualified >= settings.qualifying_requests && !settings.models().is_empty()
        && !records.reward_wallets.get(&tenant).is_some_and(|wallet| wallet.day == Some(day)))
        .then(|| json!({"day": day, "tokens": settings.daily_tokens, "requests": settings.daily_requests }))
}

pub(crate) async fn admin_stats(
    state: &AppState,
    now: DateTime<Utc>,
) -> Result<Value, CanonicalError> {
    let day = today(now);
    let (claimed_users, keys) = {
        let records = state.records.read().await;
        let claimed = records
            .reward_wallets
            .values()
            .filter(|wallet| wallet.day == Some(day))
            .count();
        let keys: HashSet<_> = records
            .api_keys
            .values()
            .filter(|key| key.reward_key)
            .map(|key| key.id)
            .collect();
        (claimed, keys)
    };
    let start = day_start(day);
    let (successful_requests, used_tokens, upstream_cost_nano_cny, pending_a6_requests) =
        if let Some(pg) = &state.pg {
            pg.reward_usage_totals(&keys.into_iter().collect::<Vec<_>>(), start, now)
                .await?
        } else {
            let batches = state.mem_logs.batches.lock().await;
            batches
                .iter()
                .flatten()
                .filter(|event| {
                    is_reward_usage(event, &keys)
                        && event.error_kind.as_deref() != Some(crate::pipeline::ROUTE_FAILOVER_KIND)
                        && (start..now).contains(&crate::routes::event_timestamp(event))
                })
                .fold(
                    (0i64, 0i64, 0i64, 0i64),
                    |(requests, tokens, cost, pending), event| {
                        let success =
                            (200..300).contains(&event.status_code) && event.error_kind.is_none();
                        let used = if success && event.cost.reward_tokens > 0 {
                            event.cost.reward_tokens
                        } else if success {
                            event
                                .usage
                                .total_input_tokens()
                                .saturating_add(event.usage.billable_output_tokens())
                        } else {
                            0
                        };
                        (
                            requests + i64::from(success),
                            tokens.saturating_add(used.min(i64::MAX as u64) as i64),
                            cost.saturating_add(event.upstream_cost_nano_cny),
                            pending + i64::from(event.a6_cost_pending),
                        )
                    },
                )
        };
    Ok(json!({
        "day": day,
        "claimed_users": claimed_users,
        "successful_requests": successful_requests,
        "used_tokens": used_tokens,
        "upstream_cost_nano_cny": upstream_cost_nano_cny,
        "pending_a6_requests": pending_a6_requests,
    }))
}

pub(crate) async fn qualifying_requests(
    state: &AppState,
    tenant: Uuid,
    now: DateTime<Utc>,
) -> Result<u32, CanonicalError> {
    let records = state.records.read().await;
    let settings = &records.site_settings.rewards;
    if !settings.active(now)
        || records
            .reward_wallets
            .get(&tenant)
            .is_some_and(|wallet| wallet.day == Some(today(now)))
    {
        return Ok(0);
    }
    let limit = settings.qualifying_requests;
    drop(records);
    if limit == 0 {
        return Ok(0);
    }
    let start = day_start(today(now));
    if let Some(pg) = &state.pg {
        return pg
            .reward_qualifying_requests(tenant, start, limit)
            .await
            .map(|count| count as u32);
    }
    let logs = state.mem_logs.batches.lock().await;
    Ok(logs
        .iter()
        .flatten()
        .filter(|event| {
            event.tenant_id == tenant
                && !event.is_self_account
                && event.account_id.is_some()
                && (200..300).contains(&event.status_code)
                && event.error_kind.is_none()
                && event.cost.total_nano_cny > 0
                && event
                    .request_id
                    .get_timestamp()
                    .is_some_and(|t| t.to_unix().0 as i64 >= start.timestamp())
        })
        .take(limit as usize)
        .count() as u32)
}

pub(crate) fn claim(
    records: &mut LocalRuntimeRecords,
    tenant: Uuid,
    qualified: u32,
    now: DateTime<Utc>,
) -> Result<(), CanonicalError> {
    let settings = records.site_settings.rewards.clone();
    crate::qq_rewards::require_membership(records, tenant)?;
    if settings.active(now) {
        available_group(records)?;
    }
    if records
        .reward_wallets
        .get(&tenant)
        .is_some_and(|wallet| wallet.day == Some(today(now)))
    {
        return Ok(());
    }
    if !settings.active(now) {
        return Err(CanonicalError::bad_request("当前没有进行中的签到活动"));
    }
    if qualified < settings.qualifying_requests {
        return Err(CanonicalError::bad_request(
            "请先完成今日需要的有效付费请求",
        ));
    }
    let wallet = records.reward_wallets.entry(tenant).or_default();
    wallet.day = Some(today(now));
    wallet.daily_remaining = settings.daily_tokens;
    wallet.daily_token_limit = Some(settings.daily_tokens);
    wallet.daily_limit = settings.daily_requests;
    wallet.daily_used_requests = 0;
    Ok(())
}

pub(crate) fn settle(records: &mut LocalRuntimeRecords, event: &mut RequestChargeEvent) -> bool {
    if event.is_self_account || event.failover_compensated || event.cost.total_nano_cny <= 0
        || event.cost.reward_tokens > 0
        || (!(200..300).contains(&event.status_code) && event.status_code != 499)
        || (event.error_kind.is_some() && event.status_code != 499)
        || !eligible(records, event.group_id, &event.model)
    {
        return false;
    }
    let used = event.usage.total_input_tokens().saturating_add(event.usage.billable_output_tokens());
    let daily_allowed = crate::qq_rewards::may_claim(records, event.tenant_id);
    let Some(wallet) = records.reward_wallets.get_mut(&event.tenant_id) else { return false; };
    let daily = if daily_allowed { used.min(wallet.daily_available(Utc::now())) } else { 0 };
    let invite = (used - daily).min(wallet.invite_remaining);
    if daily + invite == 0 { return false; }
    event.cost.apply_reward(daily + invite, used);
    if daily > 0 {
        wallet.daily_remaining -= daily;
        wallet.daily_used_requests = wallet.daily_used_requests.saturating_add(1);
    }
    wallet.invite_remaining -= invite;
    event.profit_nano_cny = event.cost.total_nano_cny.saturating_sub(event.upstream_cost_nano_cny);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ordinary_key_applies_reward_allowance_then_charges_overage() {
        use axum::{Json, Router, body::{Body, to_bytes}, http::{Request, StatusCode}, routing::post};
        use tower::ServiceExt;

        let upstream = Router::new()
            .route("/v1/responses", post(|Json(request): Json<Value>| async move {
                if request["previous_response_id"].is_null() {
                    assert_eq!(request["tools"], json!([{"type":"function","name":"lookup"}]));
                } else {
                    assert_eq!(request["previous_response_id"], "resp_first");
                }
                let id = if request["previous_response_id"].is_null() { "resp_first" } else { "resp_second" };
                Json(json!({"id":id,"object":"response","status":"completed","model":"gpt-fixture","store":true,
                    "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}],
                    "usage":{"input_tokens":30,"output_tokens":10}}))
            }))
            .route("/v1/embeddings", post(|| async {
                Json(json!({"object":"list","data":[{"index":0,"embedding":[0.1]}],"usage":{"prompt_tokens":12}}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = AppState::new_local("test-admin");
        let normal_key = state.authenticate_api_key(crate::state::DEFAULT_LOCAL_DEV_KEY).await.unwrap();
        let app = crate::build_app(state.clone());
        let post_json = |path: &str, key: &str, body: Value| {
            app.clone().oneshot(Request::post(path).header("Authorization", format!("Bearer {key}"))
                .header("Content-Type", "application/json").body(Body::from(body.to_string())).unwrap())
        };
        for (path, body) in [
            ("/admin/groups", json!({"id":normal_key.group_id,"name":"Reward fixture","slug":"reward-fixture",
                "category":"open_ai","rate_multiplier_bps":10_000,"supported_models":["gpt-fixture","text-embedding-fixture"],
                "fallback_protocols":["open_ai_responses","open_ai_chat"]})),
            ("/admin/accounts", json!({"id":"reward-upstream","name":"Reward upstream","group_id":normal_key.group_id,
                "role":"primary","priority":0,"base_url":format!("http://{address}"),
                "enabled_protocols":["open_ai_responses","open_ai_chat"],"credential":{"kind":"api_key","key":"fixture"}})),
            ("/admin/prices", json!({"model_id":"gpt-fixture","enabled":true,
                "mode":{"mode":"per_token","input_per_m_nano":1_000_000_000,"output_per_m_nano":1_000_000_000}})),
            ("/admin/prices", json!({"model_id":"text-embedding-fixture","enabled":true,
                "mode":{"mode":"per_token","input_per_m_nano":1_000_000_000,"output_per_m_nano":0}})),
        ] {
            assert_eq!(post_json(path, "test-admin", body).await.unwrap().status(), StatusCode::OK, "{path}");
        }
        let now = Utc::now();
        {
            let mut records = state.records.write().await;
            records.site_settings.rewards = RewardSettings {
                enabled: true, starts_on: Some(today(now)), group_id: Some(normal_key.group_id),
                qualifying_requests: 0, daily_tokens: 65, invite_tokens: 0, models: vec!["gpt-fixture".into(), "text-embedding-fixture".into()], ..Default::default()
            };
            claim(&mut records, normal_key.tenant_id, 0, now).unwrap();
            assert!(!records.api_keys.values().any(|key| key.reward_key));
        }
        for (path, body) in [
            ("/v1/responses", json!({"model":"gpt-fixture","input":"hi","tools":[
                {"type":"function","name":"lookup"}]})),
            ("/v1/responses", json!({"model":"gpt-fixture","input":"again","previous_response_id":"resp_first"})),
            ("/v1/embeddings", json!({"model":"text-embedding-fixture","input":"fixture"})),
        ] {
            let response = post_json(path, crate::state::DEFAULT_LOCAL_DEV_KEY, body).await.unwrap();
            let status = response.status();
            let payload = to_bytes(response.into_body(), 16_384).await.unwrap();
            assert_eq!(status, StatusCode::OK, "{path}: {}", String::from_utf8_lossy(&payload));
        }
        let records = state.records.read().await;
        let wallet = &records.reward_wallets[&normal_key.tenant_id];
        assert_eq!(wallet.daily_remaining, 0);
        assert_eq!(wallet.daily_used_requests, 2);
        assert_eq!(records.tenants[&normal_key.tenant_id].balance_nano_cny, normal_key.balance_nano_cny - 27_000);
        assert_eq!(records.api_keys.values().find(|key| key.id == normal_key.api_key_id).unwrap().spent_nano_cny, 27_000);
        task.abort();
    }

    #[test]
    fn daily_allowance_uses_beijing_midnight() {
        let before = "2026-12-15T15:59:59Z".parse().unwrap();
        let after = "2026-12-15T16:00:00Z".parse().unwrap();
        let wallet = RewardWallet {
            day: Some(today(before)),
            daily_remaining: 100,
            daily_limit: Some(1),
            ..Default::default()
        };
        assert!(wallet.daily_available(before) > 0);
        assert!(wallet.daily_available(after) == 0);
    }

    #[test]
    fn reward_weeks_start_on_the_configured_beijing_date() {
        let settings = RewardSettings {
            enabled: true,
            starts_on: Some("2026-12-16".parse().unwrap()),
            ..Default::default()
        };
        let before = "2026-12-15T15:59:59Z".parse().unwrap();
        let first = "2026-12-15T16:00:00Z".parse().unwrap();
        let second = "2026-12-22T16:00:00Z".parse().unwrap();
        assert!(!settings.active(before));
        assert!(settings.active(first));
        assert_eq!(
            settings.period(first).unwrap(),
            json!({
                "number": 1, "starts_on": "2026-12-16", "ends_on": "2026-12-22",
            })
        );
        assert_eq!(
            settings.period(second).unwrap(),
            json!({
                "number": 2, "starts_on": "2026-12-23", "ends_on": "2026-12-29",
            })
        );
    }

    #[test]
    fn legacy_settings_keep_the_model_and_limit_on_reload() {
        let mut settings: RewardSettings = serde_json::from_value(json!({
            "model": "gpt-6.2-sol", "daily_requests": 100,
        }))
        .unwrap();
        settings.normalize();
        assert_eq!(settings.models(), ["gpt-6.2-sol"]);
        assert_eq!(settings.daily_requests, Some(100));
        let fresh = RewardSettings::default();
        assert!(!fresh.enabled);
        assert_eq!(fresh.daily_requests, None);
    }

    #[tokio::test]
    async fn invitation_awards_once_at_registration_without_payment() {
        let state = AppState::new_local("reward-test");
        let mut records = state.records.write().await;
        let inviter = *records.tenants.keys().next().unwrap();
        let mut friend = records.tenants[&inviter].clone();
        friend.id = Uuid::now_v7();
        friend.invited_by = Some(inviter);
        grant_invite(&mut records, inviter, &friend);
        assert!(!records.reward_wallets.contains_key(&inviter));
        records.site_settings.rewards.enabled = true;
        grant_invite(&mut records, inviter, &friend);
        grant_invite(&mut records, inviter, &friend);
        let wallet = &records.reward_wallets[&inviter];
        assert_eq!(wallet.invite_remaining, 20_000_000);
        assert_eq!(wallet.invites.len(), 1);
        assert!(records.payment_orders.is_empty());
    }
}
