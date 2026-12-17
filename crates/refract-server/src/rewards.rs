use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use chrono::{DateTime, Days, FixedOffset, NaiveDate, Utc};
use refract_ir::{CanonicalError, EndpointKind, ErrorKind, Protocol};
use refract_store::{ApiKeySnapshot, RequestChargeEvent};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::state::{ApiKeyRecord, AppState, LocalRuntimeRecords, TenantRecord};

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
                    "请选择启用的分组和分组内支持对话的模型",
                ));
            }
        }
        Ok(())
    }
}

pub(crate) fn allows_reward_model(group: &refract_router::GroupConfig, model: &str) -> bool {
    [
        EndpointKind::Chat,
        EndpointKind::Responses,
        EndpointKind::Messages,
        EndpointKind::Gemini,
    ]
    .into_iter()
    .any(|endpoint| group.allows_endpoint(model, endpoint))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct RewardWallet {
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

pub(crate) fn has_invite_credit(wallet: Option<&RewardWallet>) -> bool {
    wallet.is_some_and(|wallet| wallet.invite_remaining > 0)
}

pub(crate) fn has_daily_credit(wallet: Option<&RewardWallet>, now: DateTime<Utc>) -> bool {
    wallet.is_some_and(|wallet| {
        wallet.day == Some(today(now))
            && wallet.daily_remaining > 0
            && wallet
                .daily_limit
                .is_none_or(|limit| wallet.daily_used_requests < limit)
    })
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
    let tenant = records.tenants.get(&tenant);
    let aff = tenant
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
    (settings.active(now) && available_group(records).is_ok()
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
        if keys.is_empty() {
            (0, 0, 0, 0)
        } else if let Some(pg) = &state.pg {
            pg.reward_usage_totals(&keys.into_iter().collect::<Vec<_>>(), start, now)
                .await?
        } else {
            let batches = state.mem_logs.batches.lock().await;
            batches
                .iter()
                .flatten()
                .filter(|event| {
                    keys.contains(&event.api_key_id)
                        && event.error_kind.as_deref() != Some(crate::pipeline::ROUTE_FAILOVER_KIND)
                        && (start..now).contains(&crate::routes::event_timestamp(event))
                })
                .fold(
                    (0i64, 0i64, 0i64, 0i64),
                    |(requests, tokens, cost, pending), event| {
                        let success =
                            (200..300).contains(&event.status_code) && event.error_kind.is_none();
                        let used = if success {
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

fn issue_key(records: &mut LocalRuntimeRecords, tenant: Uuid) -> Result<(), CanonicalError> {
    let settings = &records.site_settings.rewards;
    let group = available_group(records)?;
    let group_id = settings.group_id.expect("available group has an id");
    let key = records
        .api_keys
        .values()
        .find(|key| key.tenant_id == tenant && key.reward_key && !key.deleted);
    if key.is_some() {
        return Ok(());
    }
    let raw = refract_store::generate_api_key_hex64();
    let key = ApiKeyRecord {
        id: Uuid::now_v7(),
        tenant_id: tenant,
        group_id,
        group_slug: group.slug.clone(),
        name: "签到专用 Key".into(),
        key_prefix: format!("{}...{}", &raw[..6], &raw[raw.len() - 4..]),
        key_hash: refract_store::hash_secret(&raw),
        reward_key: true,
        quota_nano_cny: None,
        spent_nano_cny: 0,
        concurrency_limit: None,
        rpm_limit: None,
        active: true,
        created_at: Some(Utc::now()),
        routing_mode: "fixed_group".into(),
        allowed_models: settings.models().to_vec(),
        expires_at: None,
        deleted: false,
        raw_key: Some(raw),
        self_account_ids: Vec::new(),
    };
    records.api_keys.insert(key.key_hash.clone(), key);
    Ok(())
}

pub(crate) fn claim(
    records: &mut LocalRuntimeRecords,
    tenant: Uuid,
    qualified: u32,
    now: DateTime<Utc>,
) -> Result<(), CanonicalError> {
    let settings = records.site_settings.rewards.clone();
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
    issue_key(records, tenant)?;
    let wallet = records.reward_wallets.entry(tenant).or_default();
    wallet.day = Some(today(now));
    wallet.daily_remaining = settings.daily_tokens;
    wallet.daily_token_limit = Some(settings.daily_tokens);
    wallet.daily_limit = settings.daily_requests;
    wallet.daily_used_requests = 0;
    Ok(())
}

#[derive(Clone)]
pub(crate) struct CreditHold {
    tenant: Uuid,
    key: Uuid,
    day: NaiveDate,
    daily: u64,
    invite: u64,
}

pub(crate) type RewardHolds = Arc<Mutex<HashMap<Uuid, CreditHold>>>;

pub(crate) struct Reservation {
    holds: RewardHolds,
    request_id: Uuid,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.holds
            .lock()
            .expect("reward holds")
            .remove(&self.request_id);
    }
}

fn unsupported_content(body: &Value) -> bool {
    match body {
        Value::Object(fields) => {
            fields
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| {
                    matches!(
                        kind,
                        "image"
                            | "image_url"
                            | "input_image"
                            | "input_audio"
                            | "audio"
                            | "file"
                            | "input_file"
                            | "document"
                            | "item_reference"
                    )
                })
                || fields.keys().any(|name| {
                    matches!(
                        name.as_str(),
                        "inlineData" | "inline_data" | "fileData" | "file_data"
                    )
                })
                || fields
                    .iter()
                    .filter(|(name, _)| !matches!(name.as_str(), "tools" | "metadata"))
                    .any(|(_, value)| unsupported_content(value))
        }
        Value::Array(values) => values.iter().any(unsupported_content),
        _ => false,
    }
}

fn supports_tools(ingress: Protocol, body: &Value) -> bool {
    let Some(tools) = body.get("tools").filter(|tools| !tools.is_null()) else {
        return true;
    };
    tools.as_array().is_some_and(|tools| {
        tools.iter().all(|tool| match ingress {
            Protocol::AnthropicMessages => {
                tool.get("input_schema").is_some()
                    && matches!(
                        tool.get("type").and_then(Value::as_str),
                        None | Some("custom")
                    )
            }
            Protocol::GeminiGenAi => tool.as_object().is_some_and(|fields| {
                fields.len() == 1
                    && (fields.contains_key("functionDeclarations")
                        || fields.contains_key("function_declarations"))
            }),
            _ => matches!(
                tool.get("type").and_then(Value::as_str),
                Some("function" | "custom")
            ),
        })
    })
}

pub(crate) async fn reserve(
    state: &AppState,
    key: &ApiKeySnapshot,
    request_id: Uuid,
    ingress: Protocol,
    body: &mut Value,
) -> Result<Reservation, CanonicalError> {
    let guard = state.records.read().await;
    let settings = &guard.site_settings.rewards;
    if settings.group_id != Some(key.group_id) || key.allowed_models.as_slice() != settings.models()
    {
        return Err(CanonicalError::bad_request("签到模型配置已更新，请重试"));
    }
    if body
        .get("previous_response_id")
        .is_some_and(|id| !id.is_null())
        || body.get("conversation").is_some_and(|id| !id.is_null())
        || body
            .get("background")
            .is_some_and(|mode| mode != &json!(false))
        || body.get("n").is_some_and(|n| n.as_u64() != Some(1))
    {
        return Err(CanonicalError::bad_request(
            "签到专用 Key 请使用单路输出并逐次发送完整上下文",
        ));
    }
    if unsupported_content(body)
        || !supports_tools(ingress, body)
        || body
            .get("web_search_options")
            .is_some_and(|value| !value.is_null())
        || ["generationConfig", "generation_config"]
            .iter()
            .any(|field| {
                body.get(field).is_some_and(|config| {
                    ["candidateCount", "candidate_count"].iter().any(|name| {
                        config
                            .get(name)
                            .is_some_and(|count| count.as_u64() != Some(1))
                    }) || ["responseModalities", "response_modalities"]
                        .iter()
                        .any(|name| {
                            config
                                .get(name)
                                .is_some_and(|types| types != &json!(["TEXT"]))
                        })
                })
            })
        || ["cachedContent", "cached_content"]
            .iter()
            .any(|field| body.get(field).is_some_and(|value| !value.is_null()))
        || body
            .get("modalities")
            .is_some_and(|types| types != &json!(["text"]))
    {
        return Err(CanonicalError::bad_request(
            "签到专用 Key 支持文本对话和客户端函数调用",
        ));
    }
    let obj = body
        .as_object_mut()
        .ok_or_else(|| CanonicalError::bad_request("请求正文必须为 JSON 对象"))?;
    let limit = match ingress {
        Protocol::OpenAiResponses => {
            obj.insert("store".into(), json!(false));
            obj.get("max_output_tokens")
        }
        Protocol::OpenAiChat => obj
            .get("max_completion_tokens")
            .or_else(|| obj.get("max_tokens")),
        Protocol::AnthropicMessages => obj.get("max_tokens"),
        Protocol::GeminiGenAi => obj
            .get("generationConfig")
            .or_else(|| obj.get("generation_config"))
            .and_then(|config| {
                config
                    .get("maxOutputTokens")
                    .or_else(|| config.get("max_output_tokens"))
            }),
        _ => return Err(CanonicalError::bad_request("签到专用 Key 仅用于模型对话")),
    };
    // Estimate output for concurrent reservation, leaving the upstream request's output settings intact.
    let output_reservation = limit.and_then(Value::as_u64).unwrap_or(16_384);
    let now = Utc::now();
    let day = today(now);
    let mut holds = state.reward_holds.lock().expect("reward holds");
    let (held_daily, held_invite, held_requests) = credits_held(&holds, key.tenant_id, day);
    let wallet = guard.reward_wallets.get(&key.tenant_id);
    let daily = wallet
        .filter(|wallet| {
            wallet.day == Some(day)
                && wallet.daily_limit.is_none_or(|limit| {
                    wallet.daily_used_requests.saturating_add(held_requests) < limit
                })
        })
        .map_or(0, |wallet| {
            wallet.daily_remaining.saturating_sub(held_daily)
        });
    let invite = wallet.map_or(0, |wallet| {
        wallet.invite_remaining.saturating_sub(held_invite)
    });
    // The full serialized body is a conservative input estimate for ordinary text and tool definitions.
    let system_prompt_bytes = guard
        .groups
        .iter()
        .find(|group| group.id == key.group_id.to_string() && group.system_prompt_enabled)
        .map_or(0, |group| group.system_prompt.len());
    let input = (body.to_string().len() as u64).saturating_add(system_prompt_bytes as u64);
    let available = daily.saturating_add(invite);
    if available <= input {
        return Err(CanonicalError::new(
            ErrorKind::RateLimited,
            429,
            "签到专用 Key 的可用 Token 不足，或今日签到次数已用尽",
        ));
    }
    let estimate = input
        .saturating_add(output_reservation)
        .saturating_add(1024)
        .min(available);
    let daily = daily.min(estimate);
    holds.insert(
        request_id,
        CreditHold {
            tenant: key.tenant_id,
            key: key.api_key_id,
            day,
            daily,
            invite: estimate - daily,
        },
    );
    Ok(Reservation {
        holds: state.reward_holds.clone(),
        request_id,
    })
}

fn credits_held(
    holds: &HashMap<Uuid, CreditHold>,
    tenant: Uuid,
    day: NaiveDate,
) -> (u64, u64, u32) {
    holds.values().filter(|hold| hold.tenant == tenant).fold(
        (0u64, 0u64, 0u32),
        |(daily, invite, count), hold| {
            (
                daily.saturating_add(if hold.day == day { hold.daily } else { 0 }),
                invite.saturating_add(hold.invite),
                count + u32::from(hold.day == day && hold.daily > 0),
            )
        },
    )
}

pub(crate) async fn settle(state: &AppState, event: &RequestChargeEvent) {
    let cancelled_with_usage = event.status_code == 499
        && (event.usage.total_input_tokens() > 0 || event.usage.billable_output_tokens() > 0);
    if !cancelled_with_usage && (!(200..300).contains(&event.status_code) || event.error_kind.is_some()) {
        return;
    }
    if !state
        .reward_holds
        .lock()
        .expect("reward holds")
        .contains_key(&event.request_id)
    {
        return;
    }
    {
        let mut records = state.records.write().await;
        let mut holds = state.reward_holds.lock().expect("reward holds");
        let Some(hold) = holds.remove(&event.request_id) else {
            return;
        };
        if hold.key != event.api_key_id || hold.tenant != event.tenant_id {
            return;
        }
        if let Some(wallet) = records.reward_wallets.get_mut(&hold.tenant) {
            let used = event
                .usage
                .total_input_tokens()
                .saturating_add(event.usage.billable_output_tokens());
            let used = if used == 0 {
                hold.daily + hold.invite
            } else {
                used
            };
            let (held_daily, held_invite, _) = credits_held(&holds, hold.tenant, hold.day);
            let original_day = wallet.day == Some(hold.day);
            let available_daily = if original_day && hold.daily > 0 {
                wallet.daily_remaining.saturating_sub(held_daily)
            } else {
                hold.daily
            };
            let from_daily = used.min(available_daily);
            if original_day && from_daily > 0 {
                wallet.daily_used_requests = wallet.daily_used_requests.saturating_add(1);
                wallet.daily_remaining -= from_daily;
            }
            let from_invites =
                (used - from_daily).min(wallet.invite_remaining.saturating_sub(held_invite));
            wallet.invite_remaining -= from_invites;
            if used > from_daily + from_invites {
                tracing::warn!(request_id = %event.request_id, used, deducted = from_daily + from_invites,
                    "上游返回的签到用量超过剩余额度");
            }
        }
    }
    state.persist_site_state().await;
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(has_daily_credit(Some(&wallet), before));
        assert!(!has_daily_credit(Some(&wallet), after));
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
