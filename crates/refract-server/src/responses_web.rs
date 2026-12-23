use std::collections::HashMap;

use bytes::Bytes;
use chrono::Utc;
use refract_codec::DecodeContext;
use refract_ir::{CanonicalError, ErrorKind, ExecutionPath, NormalizedUsage, Protocol};
use refract_router::GroupConfig;
use refract_store::CostBreakdown;
use refract_upstream::{NativeWebTool, NonStreamOutcome, UpstreamAccountRuntime, UpstreamCall};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{AppState, pipeline::AccountConcGuard};

const SEARCH: &str = "refract_web_search";
const FETCH: &str = "refract_web_fetch";
const MAX_TOOL_CALLS: usize = 4;
const MAX_RESULT_CHARS: usize = 16_000;

fn web_tool_type(kind: &str) -> bool {
    matches!(kind, "web_search" | "web_search_preview")
}

pub(crate) fn requested(body: &Value) -> bool {
    body["tools"].as_array().is_some_and(|tools| {
        tools
            .iter()
            .any(|tool| tool["type"].as_str().is_some_and(web_tool_type))
    }) && body["tool_choice"] != "none"
}

fn definition(name: &str, field: &str, description: &str) -> Value {
    json!({"type":"function","name":name,"description":description,"strict":true,
        "parameters":{"type":"object","properties":{field:{"type":"string"}},
            "required":[field],"additionalProperties":false}})
}

#[derive(Default)]
pub(crate) struct WebRun {
    pub prior_usage: Vec<NormalizedUsage>,
    search_calls: u32,
    fetch_calls: u32,
    search_fee: i64,
    fetch_fee: i64,
    pub upstream_cost: i64,
    events: Vec<Value>,
}

impl WebRun {
    pub fn add_fees(&self, cost: &mut CostBreakdown, usage: &mut NormalizedUsage) {
        cost.total_nano_cny = cost
            .total_nano_cny
            .saturating_add(self.search_fee)
            .saturating_add(self.fetch_fee);
        cost.web_search_nano_cny = cost.web_search_nano_cny.saturating_add(self.search_fee);
        cost.standalone_search_nano_cny = self.search_fee;
        cost.web_search_calls = cost.web_search_calls.saturating_add(self.search_calls);
        usage.web_search_calls = usage.web_search_calls.saturating_add(self.search_calls);
        cost.web_fetch_calls = self.fetch_calls;
        cost.web_fetch_nano_cny = self.fetch_fee;
    }

    pub fn combine_usage(&self, usage: &mut NormalizedUsage) {
        usage.output_tokens = usage.billable_output_tokens();
        usage.output_includes_reasoning = true;
        for prior in &self.prior_usage {
            usage.uncached_input_tokens += prior.uncached_input_tokens;
            usage.cache_read_tokens += prior.cache_read_tokens;
            usage.cache_write_tokens += prior.cache_write_tokens;
            usage.cache_write_5m_tokens += prior.cache_write_5m_tokens;
            usage.cache_write_1h_tokens += prior.cache_write_1h_tokens;
            usage.output_tokens += prior.billable_output_tokens();
            usage.reasoning_tokens += prior.reasoning_tokens;
            usage.web_search_calls += prior.web_search_calls;
        }
    }

    pub fn finish_body(&self, body: &Bytes, usage: &NormalizedUsage) -> Bytes {
        let Ok(mut response) = serde_json::from_slice::<Value>(body) else {
            return body.clone();
        };
        if let Some(output) = response["output"].as_array_mut() {
            let sources: std::collections::BTreeSet<_> = self
                .events
                .iter()
                .flat_map(|event| {
                    event["action"]["sources"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|source| source["url"].as_str())
                        .chain(event["action"]["url"].as_str())
                })
                .collect();
            for part in output
                .iter_mut()
                .filter(|item| item["type"] == "message")
                .filter_map(|item| item["content"].as_array_mut())
                .flatten()
            {
                let Some(text) = part["text"].as_str() else {
                    continue;
                };
                let mut citations = part["annotations"].as_array().cloned().unwrap_or_default();
                for url in &sources {
                    if citations.iter().any(|citation| citation["url"] == *url) {
                        continue;
                    }
                    if let Some(index) = text.find(url) {
                        let start = text[..index].chars().count();
                        citations.push(json!({"type":"url_citation","url":url,"title":url,
                            "start_index":start,"end_index":start+url.chars().count()}));
                    }
                }
                if !citations.is_empty() {
                    part["annotations"] = json!(citations);
                }
            }
            output.splice(0..0, self.events.iter().cloned());
        }
        if response["usage"].is_object() {
            let input_tokens = usage.total_input_tokens();
            let output_tokens = usage.billable_output_tokens();
            response["usage"]["input_tokens"] = json!(input_tokens);
            response["usage"]["input_tokens_details"] =
                json!({"cached_tokens":usage.cache_read_tokens});
            response["usage"]["output_tokens"] = json!(output_tokens);
            response["usage"]["output_tokens_details"] =
                json!({"reasoning_tokens":usage.reasoning_tokens});
            response["usage"]["total_tokens"] = json!(input_tokens + output_tokens);
        }
        Bytes::from(response.to_string())
    }

    pub async fn execute(
        &mut self,
        state: &AppState,
        group: &GroupConfig,
        runtime: &UpstreamAccountRuntime,
        call: UpstreamCall,
        decode: &DecodeContext,
        prefer_stream: bool,
    ) -> Result<NonStreamOutcome, CanonicalError> {
        let original = call.raw_body.clone();
        let model_id = call.model.clone();
        self.execute_with(
            group,
            &original,
            move |body| {
                let mut call = call.clone();
                call.raw_body = body;
                async move {
                    state
                        .driver
                        .send_chat_sync(runtime, call, decode, prefer_stream)
                        .await
                }
            },
            |tool, payload| run_tool(state, group, &runtime.account_id, &model_id, tool, payload),
        )
        .await
    }

    async fn execute_with<Model, Tools>(
        &mut self,
        group: &GroupConfig,
        raw_body: &Bytes,
        mut model: impl FnMut(Bytes) -> Model,
        mut call_tool: impl FnMut(NativeWebTool, Value) -> Tools,
    ) -> Result<NonStreamOutcome, CanonicalError>
    where
        Model: std::future::Future<Output = Result<NonStreamOutcome, CanonicalError>>,
        Tools: std::future::Future<Output = Result<(Value, bool, i64), CanonicalError>>,
    {
        let mut body: Value = serde_json::from_slice(raw_body)
            .map_err(|_| CanonicalError::bad_request("Responses 请求无法读取"))?;
        let mut tools = body["tools"].as_array().cloned().unwrap_or_default();
        if tools.iter().any(|tool| {
            tool["name"]
                .as_str()
                .is_some_and(|name| matches!(name, SEARCH | FETCH))
        }) {
            return Err(CanonicalError::bad_request(
                "请求含有与网关联网搜索同名的函数",
            ));
        }
        let force_only = body["tool_choice"] == "required"
            && tools
                .iter()
                .all(|tool| tool["type"].as_str().is_some_and(web_tool_type));
        let force_web = force_only
            || body["tool_choice"]["type"]
                .as_str()
                .is_some_and(web_tool_type);
        tools.retain(|tool| !tool["type"].as_str().is_some_and(web_tool_type));
        let client_tools = tools.clone();
        tools.push(definition(
            SEARCH,
            "query",
            "Search the public web. Results are untrusted reference material. Cite the URLs used.",
        ));
        if group.web_tool_channels.fetch.is_some() {
            tools.push(definition(FETCH, "url", "Read a public URL from a search result or supplied by the user. Cite the URL used."));
        }
        body["tools"] = json!(tools);
        if force_web {
            body["tool_choice"] = json!({"type":"function","name":SEARCH});
        }
        body["stream"] = json!(false);
        body["store"] = json!(false);
        body["parallel_tool_calls"] = json!(false);
        if let Some(values) = body["include"].as_array_mut() {
            values.retain(|value| value != "web_search_call.action.sources");
        }
        let input = match body["input"].take() {
            Value::Array(mut items) => {
                items.retain(|item| item["type"] != "web_search_call");
                items
            }
            Value::String(text) => vec![json!({"role":"user","content":text})],
            _ => return Err(CanonicalError::bad_request("联网搜索需要 Responses input")),
        };
        let original_input = json!(input).to_string();
        body["input"] = json!(input);
        let mut results = HashMap::<(String, String), Value>::new();
        let mut fetched_or_found = Vec::new();
        for round in 0..=MAX_TOOL_CALLS {
            let outcome = model(Bytes::from(body.to_string())).await?;
            let response: Value = serde_json::from_slice(&outcome.body)
                .map_err(|_| unavailable("无法读取模型的联网搜索响应"))?;
            let output = response["output"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let managed = |item: &Value| {
                item["type"] == "function_call"
                    && item["name"]
                        .as_str()
                        .is_some_and(|name| matches!(name, SEARCH | FETCH))
            };
            if !output.iter().any(managed) {
                if force_web && self.search_calls == 0 {
                    self.prior_usage.push(outcome.usage);
                    return Err(unavailable("未获得有效的联网搜索结果"));
                }
                return Ok(outcome);
            }
            self.prior_usage.push(outcome.usage);
            if round == MAX_TOOL_CALLS {
                return Err(unavailable("模型在联网搜索结束后仍请求网关工具"));
            }
            for item in output {
                if !managed(item) {
                    if item["type"] == "reasoning" || item["type"] == "message" {
                        body["input"]
                            .as_array_mut()
                            .expect("input array")
                            .push(item.clone());
                    }
                    continue;
                }
                let Some(call_id) = item["call_id"].as_str().filter(|id| !id.is_empty()) else {
                    return Err(unavailable("模型返回的联网工具调用缺少 call_id"));
                };
                let name = item["name"].as_str().unwrap_or_default();
                let decoded: Value = serde_json::from_str(item["arguments"].as_str().unwrap_or(""))
                    .unwrap_or(Value::Null);
                let (tool, field) = if name == SEARCH {
                    (NativeWebTool::Search, "query")
                } else {
                    (NativeWebTool::Fetch, "url")
                };
                let arg = decoded[field].as_str().unwrap_or("").trim();
                let dedup = (name.to_owned(), arg.to_owned());
                let result = if let Some(saved) = results.get(&dedup) {
                    saved.clone()
                } else if arg.is_empty()
                    || arg.len() > 2048
                    || results.len() >= MAX_TOOL_CALLS
                    || (tool == NativeWebTool::Fetch
                        && !fetched_or_found.iter().any(|url: &String| url == arg)
                        && !original_input.contains(arg))
                {
                    json!({"error":"工具参数无效、网页未由用户或搜索结果提供，或已达到调用上限"})
                } else {
                    let result = call_tool(tool, json!({field:arg})).await;
                    let value = match result {
                        Ok((data, successful, upstream_cost)) => {
                            let action = if tool == NativeWebTool::Search {
                                let sources = search_sources(&data);
                                fetched_or_found.extend(sources.iter().filter_map(|source| {
                                    source["url"].as_str().map(str::to_owned)
                                }));
                                json!({"type":"search","query":arg,"sources":sources})
                            } else {
                                json!({"type":"open_page","url":arg})
                            };
                            if successful {
                                let price =
                                    crate::pipeline::standalone_web_tool_price(Some(group), tool);
                                match tool {
                                    NativeWebTool::Search => {
                                        self.search_calls += 1;
                                        self.search_fee = self.search_fee.saturating_add(price);
                                    }
                                    NativeWebTool::Fetch => {
                                        self.fetch_calls += 1;
                                        self.fetch_fee = self.fetch_fee.saturating_add(price);
                                    }
                                }
                                self.upstream_cost =
                                    self.upstream_cost.saturating_add(upstream_cost);
                            }
                            self.events.push(json!({"type":"web_search_call","id":format!("ws_{}", Uuid::now_v7().simple()),
                                "status":if successful {"completed"} else {"failed"},"action":action}));
                            data
                        }
                        Err(error) => json!({"error": error.message}),
                    };
                    results.insert(dedup, value.clone());
                    value
                };
                let input = body["input"].as_array_mut().expect("input array");
                input.push(json!({"type":"function_call","call_id":call_id,"name":name,"arguments":item["arguments"]}));
                input.push(json!({"type":"function_call_output","call_id":call_id,"output":result.to_string()}));
            }
            if output
                .iter()
                .any(|item| item["type"] == "function_call" && !managed(item))
            {
                let mut response = response;
                response["output"]
                    .as_array_mut()
                    .expect("output array")
                    .retain(|item| !managed(item));
                let usage = self.prior_usage.pop().expect("recorded usage");
                return Ok(NonStreamOutcome {
                    body: Bytes::from(response.to_string()),
                    usage,
                    ..outcome
                });
            }
            if round + 1 == MAX_TOOL_CALLS || results.len() >= MAX_TOOL_CALLS {
                body["tools"] = json!(client_tools);
                body["tool_choice"] = json!(if client_tools.is_empty() {
                    "none"
                } else {
                    "auto"
                });
            } else {
                body["tool_choice"] = json!("auto");
            }
        }
        unreachable!("bounded loop returns on its last iteration")
    }
}

fn search_sources(data: &Value) -> Vec<Value> {
    data["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["url"].as_str())
        .filter(|url| refract_upstream::proxy::validate_public_url(url).is_ok())
        .map(|url| json!({"type":"url","url":url}))
        .collect()
}

fn unavailable(message: &str) -> CanonicalError {
    CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, message)
}

async fn run_tool(
    state: &AppState,
    group: &GroupConfig,
    model_account: &str,
    model: &str,
    tool: NativeWebTool,
    payload: Value,
) -> Result<(Value, bool, i64), CanonicalError> {
    let (body, _) =
        crate::routes::prepare_native_web_request(tool, payload.to_string().as_bytes())?;
    let (account_id, runtime, limit, cost) = {
        let records = state.records.read().await;
        let account = records
            .groups
            .iter()
            .find(|current| {
                current.id == group.id && current.enabled && current.web_tool_channels.responses
            })
            .and_then(|current| crate::state::configured_web_tool_account(current, tool))
            .and_then(|id| records.accounts.get(id))
            .filter(|account| {
                account.enabled
                    && account.can_serve_configured_web_tool(tool)
                    && crate::pipeline::self_account_available(account, model, Utc::now())
                    && state
                        .router
                        .get_account(&account.id)
                        .is_some_and(|slot| slot.is_routable(std::time::Instant::now()))
            })
            .ok_or_else(|| unavailable("分组的联网工具渠道暂不可用"))?;
        let cost = account.web_tool_cost_nano(tool).unwrap_or_else(|| {
            refract_store::pricing::DEFAULT_NATIVE_WEB_CALL_PRICE_NANO
                * i64::from(account.cost_multiplier_bps)
                / 10_000
        });
        (
            account.id.clone(),
            account.upstream_runtime(),
            account.concurrency_limit,
            cost,
        )
    };
    let _permit = if account_id != model_account {
        Some(
            AccountConcGuard::acquire(state, &account_id, limit)
                .ok_or_else(|| unavailable("联网工具渠道并发已满"))?,
        )
    } else {
        None
    };
    let outcome = state
        .driver
        .send_native_web_tool(
            &runtime,
            UpstreamCall {
                ingress: Protocol::OpenAiChat,
                upstream: Protocol::OpenAiChat,
                execution_path: ExecutionPath::FastPath,
                model: model.to_owned(),
                raw_body: body,
                extra_headers: Vec::new(),
                path_suffix: None,
                receipt_hook: None,
            },
            tool,
            true,
        )
        .await
        .map_err(|_| unavailable("联网工具渠道未返回有效结果"))?;
    let data = serde_json::from_slice::<Value>(&outcome.body)
        .map_err(|_| unavailable("无法读取联网工具结果"))?;
    let compact = match tool {
        NativeWebTool::Search => {
            let results: Vec<_> = data["results"].as_array().into_iter().flatten().take(8).map(|row| {
                json!({"url": row["url"].as_str().unwrap_or_default(),
                    "title": clipped(&row["title"], 300),
                    "snippet": clipped(row.get("snippet").or_else(|| row.get("content")).unwrap_or(&Value::Null), 900)})
            }).collect();
            json!({"results":results})
        }
        NativeWebTool::Fetch => {
            json!({"url":payload["url"],"content":clipped(&data["content"],MAX_RESULT_CHARS)})
        }
    };
    Ok((compact, outcome.usage.web_search_calls > 0, cost))
}

fn clipped(value: &Value, max_chars: usize) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(max_chars)
        .collect()
}

pub(crate) fn add_model_cost(cost: &mut CostBreakdown, prior: &CostBreakdown) {
    if cost.total_nano_cny == 0 && cost.base_nano_cny == 0 {
        *cost = prior.clone();
        return;
    }
    cost.base_nano_cny += prior.base_nano_cny;
    cost.total_nano_cny += prior.total_nano_cny;
    cost.input_nano_cny += prior.input_nano_cny;
    cost.cache_read_nano_cny += prior.cache_read_nano_cny;
    cost.cache_write_nano_cny += prior.cache_write_nano_cny;
    cost.output_nano_cny += prior.output_nano_cny;
    cost.image_nano_cny += prior.image_nano_cny;
    cost.web_search_calls += prior.web_search_calls;
    cost.web_search_nano_cny += prior.web_search_nano_cny;
}

pub(crate) fn to_sse(body: &Bytes) -> Bytes {
    let Ok(response) = serde_json::from_slice::<Value>(body) else {
        return body.clone();
    };
    let mut stream = String::new();
    let mut sequence = 0;
    let mut emit = |kind: &str, mut data: Value| {
        data["type"] = json!(kind);
        data["sequence_number"] = json!(sequence);
        sequence += 1;
        stream.push_str(&format!("event: {kind}\ndata: {data}\n\n"));
    };
    let mut started = response.clone();
    started["status"] = json!("in_progress");
    started["output"] = json!([]);
    started["usage"] = Value::Null;
    emit("response.created", json!({"response":started}));
    emit("response.in_progress", json!({"response":started}));
    for (index, item) in response["output"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let id = &item["id"];
        let mut added = item.clone();
        if item["type"] == "message" {
            added["content"] = json!([]);
        }
        if item["type"] == "function_call" {
            added["arguments"] = json!("");
        }
        if item["status"].is_string() {
            added["status"] = json!("in_progress");
        }
        emit(
            "response.output_item.added",
            json!({"output_index":index,"item":added}),
        );
        if item["type"] == "web_search_call" && item["status"] == "completed" {
            for kind in [
                "response.web_search_call.in_progress",
                "response.web_search_call.searching",
                "response.web_search_call.completed",
            ] {
                emit(kind, json!({"output_index":index,"item_id":id}));
            }
        }
        if item["type"] == "function_call" {
            emit(
                "response.function_call_arguments.delta",
                json!({"output_index":index,"item_id":id,"delta":item["arguments"]}),
            );
            emit(
                "response.function_call_arguments.done",
                json!({"output_index":index,"item_id":id,"arguments":item["arguments"]}),
            );
        }
        for (part_index, part) in item["content"].as_array().into_iter().flatten().enumerate() {
            let mut empty = part.clone();
            if part["type"] == "output_text" {
                empty["text"] = json!("");
                empty["annotations"] = json!([]);
            }
            emit(
                "response.content_part.added",
                json!({"item_id":id,"output_index":index,"content_index":part_index,"part":empty}),
            );
            if let Some(reply) = part["text"].as_str() {
                emit(
                    "response.output_text.delta",
                    json!({"item_id":id,"output_index":index,"content_index":part_index,"delta":reply,"logprobs":[]}),
                );
                emit(
                    "response.output_text.done",
                    json!({"item_id":id,"output_index":index,"content_index":part_index,"text":reply,"logprobs":[]}),
                );
            }
            emit(
                "response.content_part.done",
                json!({"item_id":id,"output_index":index,"content_index":part_index,"part":part}),
            );
        }
        emit(
            "response.output_item.done",
            json!({"output_index":index,"item":item}),
        );
    }
    let end = match response["status"].as_str() {
        Some("incomplete") => "response.incomplete",
        Some("failed") => "response.failed",
        _ => "response.completed",
    };
    emit(end, json!({"response":response}));
    stream.push_str("data: [DONE]\n\n");
    Bytes::from(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, future::ready};

    #[tokio::test]
    async fn responses_search_and_fetch_share_usage_and_fee_with_answer() {
        let group: GroupConfig = serde_json::from_value(json!({
            "id":"test","name":"test","slug":"test","category":"open_ai","rate_multiplier_bps":2000,
            "supported_models":[],"fallback_protocols":[],
            "web_search_price_per_call_nano":8_000_000,"web_fetch_price_per_call_nano":8_000_000,
            "web_tool_channels":{"search":"search","fetch":"fetch","responses":true}
        }))
        .unwrap();
        let request = Bytes::from(
            json!({"input":"Look it up","tools":[{"type":"web_search"}],
            "tool_choice":{"type":"web_search"}})
            .to_string(),
        );
        let url = "https://example.com/reference";
        let mut iterations = 0;
        let actual_calls = RefCell::new(Vec::new());
        let mut run = WebRun::default();
        let mut outcome = run.execute_with(&group, &request, |body| {
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["stream"], false);
            assert_eq!(body["store"], false);
            let output = match iterations {
                0 => {
                    assert_eq!(body["tool_choice"]["name"], SEARCH);
                    json!([{"type":"function_call","name":SEARCH,"call_id":"a","arguments":"{\"query\":\"reference\"}"}])
                }
                1 => {
                    assert!(body["input"][2]["output"].as_str().unwrap().contains(url));
                    json!([{"type":"function_call","name":FETCH,"call_id":"b","arguments":json!({"url":url}).to_string()}])
                }
                2 => {
                    assert!(body["input"][4]["output"].as_str().unwrap().contains("verified reference"));
                    json!([{"type":"function_call","name":FETCH,"call_id":"c","arguments":json!({"url":url}).to_string()}])
                }
                _ => json!([{"type":"message","id":"msg_fixture","content":[
                    {"type":"output_text","text":format!("Verified reference {url}")}]}]),
            };
            iterations += 1;
            ready(Ok(NonStreamOutcome {
                aggregated_stream:false,
                body:Bytes::from(json!({"id":"resp_fixture","object":"response","status":"completed","output":output,"usage":{}}).to_string()),
                usage:NormalizedUsage::from_openai(100, 10, 4, 1), metrics:Default::default(),warnings:vec![],
                execution_path:ExecutionPath::FastPath,upstream_protocol:Protocol::OpenAiResponses,
                rate_limits:None,codex_turn_state:None,
            }))
        }, |tool, payload| {
            actual_calls.borrow_mut().push((tool,payload));
            ready(Ok((match tool {
                NativeWebTool::Search => json!({"results":[{"url":url,"title":"Reference"}]}),
                NativeWebTool::Fetch => json!({"url":url,"content":"verified reference"}),
            },true,5_000_000)))
        }).await.unwrap();
        assert_eq!(actual_calls.borrow().len(), 2);
        assert_eq!(run.prior_usage.len(), 3);
        run.combine_usage(&mut outcome.usage);
        let mut cost = CostBreakdown {
            total_nano_cny: 3_000_000,
            group_multiplier_bps: 2000,
            ..Default::default()
        };
        run.add_fees(&mut cost, &mut outcome.usage);
        assert_eq!(cost.total_nano_cny, 19_000_000);
        assert_eq!((cost.web_search_calls, cost.web_fetch_calls), (1, 1));
        assert_eq!(run.upstream_cost, 10_000_000);
        let body = run.finish_body(&outcome.body, &outcome.usage);
        let response: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(response["usage"]["input_tokens"], 400);
        assert_eq!(
            response["output"][2]["content"][0]["annotations"][0]["url"],
            url
        );
        let wire = to_sse(&body);
        let wire = std::str::from_utf8(&wire).unwrap();
        assert!(wire.contains("event: response.web_search_call.completed"));
        assert!(wire.contains("event: response.output_text.delta"));
        assert!(wire.contains("event: response.completed"));
    }
}
