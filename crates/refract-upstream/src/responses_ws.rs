use std::{
    sync::{Arc, Mutex as SyncMutex},
    time::Duration,
};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use refract_ir::{CanonicalError, ErrorKind};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::{client::generate_key, derive_accept_key},
        protocol::{Role, WebSocketConfig},
    },
};

use crate::driver::{ByteChunkStream, map_http_error};

type Socket = WebSocketStream<reqwest::Upgraded>;

struct Connection {
    identity: [u8; 32],
    socket: Socket,
}

/// One upstream connection per downstream WebSocket. A connection is reusable
/// only after a terminal event and within the same account, URL and credentials.
#[derive(Clone, Default)]
pub struct ResponsesWebSocketSession {
    connection: Arc<Mutex<Option<Connection>>>,
    continuation: Arc<SyncMutex<Option<(String, String)>>>,
}

impl std::fmt::Debug for ResponsesWebSocketSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResponsesWebSocketSession")
            .finish_non_exhaustive()
    }
}

fn interrupted(message: &'static str) -> CanonicalError {
    CanonicalError::new(ErrorKind::StreamInterrupted, 502, message)
}

pub fn responses_continuation_error(reason: &str) -> CanonicalError {
    CanonicalError::bad_request(format!("{reason}，请发送完整上下文开启新请求"))
        .with_upstream_meta(Some("previous_response_not_found".into()), None, None)
}

impl ResponsesWebSocketSession {
    pub fn remember_response(&self, id: &str, destination: String) {
        if let Ok(mut continuation) = self.continuation.lock() {
            *continuation = Some((id.to_owned(), destination));
        }
    }

    pub fn response_destination(&self, id: &str) -> Option<String> {
        self.continuation
            .lock()
            .ok()?
            .as_ref()
            .filter(|(previous, _)| previous == id)
            .map(|(_, destination)| destination.clone())
    }

    pub(crate) async fn send(
        &self,
        client: &reqwest::Client,
        account_id: &str,
        url: &str,
        headers: &[(String, String)],
        body: &Bytes,
        timeout: Duration,
    ) -> Result<(reqwest::header::HeaderMap, ByteChunkStream), CanonicalError> {
        let mut payload: Value = serde_json::from_slice(body)
            .map_err(|_| CanonicalError::bad_request("Responses WebSocket 请求需要 JSON 对象"))?;
        let object = payload
            .as_object_mut()
            .ok_or_else(|| CanonicalError::bad_request("Responses WebSocket 请求需要 JSON 对象"))?;
        object.remove("stream");
        object.insert("type".into(), Value::String("response.create".into()));
        let has_previous = object
            .get("previous_response_id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.trim().is_empty());
        let previous_is_local = object
            .get("previous_response_id")
            .and_then(Value::as_str)
            .is_some_and(|id| self.response_destination(id).is_some());
        let connection_failure = move |reason: &'static str| {
            if previous_is_local {
                responses_continuation_error(reason)
            } else {
                interrupted(reason)
            }
        };
        let frame = Message::Text(payload.to_string().into());

        let mut identity = Sha256::new();
        for part in std::iter::once(account_id)
            .chain(std::iter::once(url))
            .chain(
                headers
                    .iter()
                    .flat_map(|(name, value)| [name.as_str(), value.as_str()]),
            )
        {
            identity.update(part.len().to_be_bytes());
            identity.update(part.as_bytes());
        }
        let identity: [u8; 32] = identity.finalize().into();
        let mut slot = self.connection.clone().lock_owned().await;
        let cached = slot.take();
        let changed = cached.as_ref().is_some_and(|connection| connection.identity != identity);
        let cached = cached.filter(|connection| connection.identity == identity);
        let (mut socket, response_headers) = match cached {
            Some(connection) => (connection.socket, reqwest::header::HeaderMap::new()),
            None if previous_is_local => {
                let reason = if changed {
                    "原 WebSocket 的认证或连接参数已更新"
                } else {
                    "原 WebSocket 连接已失效"
                };
                return Err(responses_continuation_error(reason));
            }
            None => {
                open_responses_websocket(client, url, headers, timeout.min(Duration::from_secs(20)))
                    .await?
            }
        };
        if !matches!(
            tokio::time::timeout(timeout, socket.send(frame)).await,
            Ok(Ok(()))
        ) {
            return Err(if has_previous {
                responses_continuation_error("原 WebSocket 连接已断开")
            } else {
                interrupted("上游 WebSocket 发送失败")
            });
        }

        let frames =
            futures_util::stream::unfold(Some((slot, socket, false)), move |state| async move {
                let (mut slot, mut socket, events_started) = state?;
                loop {
                    match tokio::time::timeout(timeout, socket.next()).await {
                        Ok(Some(Ok(Message::Text(text)))) => {
                            let Ok(event) = serde_json::from_str::<Value>(&text) else {
                                return Some((
                                    Err(interrupted("上游 WebSocket 返回了无效的 JSON")),
                                    None,
                                ));
                            };
                            let event_type = event["type"].as_str();
                            if !events_started
                                && matches!(event_type, Some("error" | "response.failed"))
                            {
                                return Some((Err(response_error(&event)), None));
                            }
                            let terminal = matches!(
                                event_type,
                                Some(
                                    "response.completed"
                                        | "response.incomplete"
                                        | "response.failed"
                                        | "error"
                                )
                            );
                            let chunk = Bytes::from(format!("data: {}\n\n", event));
                            if terminal {
                                if matches!(
                                    event_type,
                                    Some("response.completed" | "response.incomplete")
                                ) {
                                    *slot = Some(Connection { identity, socket });
                                }
                                return Some((Ok(chunk), None));
                            }
                            return Some((Ok(chunk), Some((slot, socket, true))));
                        }
                        Ok(Some(Ok(Message::Ping(_)))) => {
                            if matches!(
                                tokio::time::timeout(timeout, socket.flush()).await,
                                Ok(Ok(()))
                            ) {
                                continue;
                            }
                            return Some((Err(connection_failure("上游 WebSocket 心跳响应失败")), None));
                        }
                        Ok(Some(Ok(Message::Pong(_)))) => continue,
                        Err(_) => {
                            if previous_is_local {
                                return Some((Err(connection_failure("原 WebSocket 已超时")), None));
                            }
                            return Some((
                                Err(CanonicalError::new(
                                    ErrorKind::UpstreamTimeout,
                                    504,
                                    "等待上游 WebSocket 消息超时",
                                )),
                                None,
                            ));
                        }
                        _ => {
                            return Some((
                                Err(connection_failure("上游 WebSocket 在请求完成前断开")),
                                None,
                            ));
                        }
                    }
                }
            });
        Ok((response_headers, Box::pin(frames)))
    }
}

fn response_error(event: &Value) -> CanonicalError {
    let error = event
        .get("error")
        .or_else(|| event.pointer("/response/error"))
        .filter(|error| error.is_object())
        .unwrap_or(event);
    let code = error["code"].as_str().unwrap_or_default();
    let status = event["status"]
        .as_u64()
        .or_else(|| event["status_code"].as_u64())
        .and_then(|value| u16::try_from(value).ok())
        .filter(|status| (400..=599).contains(status))
        .unwrap_or_else(|| match code {
            "rate_limit_exceeded" | "insufficient_quota" => 429,
            "server_error" | "server_is_overloaded" => 503,
            "model_not_found" => 404,
            "invalid_api_key" | "invalid_token" | "token_expired" | "token_revoked" | "token_invalidated" | "unauthorized" => 401,
            _ if error["type"] == "authentication_error" => 401,
            _ => 400,
        });
    map_http_error(
        status,
        &serde_json::json!({"error": error}).to_string(),
        None,
    )
}

pub async fn open_responses_websocket(
    client: &reqwest::Client,
    url: &str,
    headers: &[(String, String)],
    timeout: Duration,
) -> Result<(Socket, reqwest::header::HeaderMap), CanonicalError> {
    tokio::time::timeout(timeout, async {
        let key = generate_key();
        let accept = derive_accept_key(key.as_bytes());
        let mut request = client
            .get(url)
            .version(reqwest::Version::HTTP_11)
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", key);
        for (name, value) in headers {
            request = request.header(name.as_str(), value.as_str());
        }
        let response = request
            .send()
            .await
            .map_err(|_| interrupted("无法连接上游 WebSocket"))?;
        if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            let status = response.status().as_u16();
            if status >= 400 {
                let body = response.text().await.unwrap_or_default();
                return Err(map_http_error(status, &body, None));
            }
            return Err(CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                format!("上游 WebSocket 升级返回 HTTP {status}"),
            ));
        }
        let response_headers = response.headers().clone();
        if response_headers
            .get("Sec-WebSocket-Accept")
            .and_then(|value| value.to_str().ok())
            != Some(accept.as_str())
            || !response_headers
                .get("Upgrade")
                .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"))
            || !response_headers.get_all("Connection").iter().any(|value| {
                value.to_str().is_ok_and(|value| {
                    value
                        .split(',')
                        .any(|part| part.trim().eq_ignore_ascii_case("upgrade"))
                })
            })
        {
            return Err(interrupted("上游 WebSocket 握手验证失败"));
        }
        let io = response
            .upgrade()
            .await
            .map_err(|_| interrupted("上游 WebSocket 升级失败"))?;
        let config = WebSocketConfig::default().max_message_size(Some(16 * 1024 * 1024));
        Ok((
            WebSocketStream::from_raw_socket(io, Role::Client, Some(config)).await,
            response_headers,
        ))
    })
    .await
    .map_err(|_| CanonicalError::new(ErrorKind::UpstreamTimeout, 504, "上游 WebSocket 握手超时"))?
}
