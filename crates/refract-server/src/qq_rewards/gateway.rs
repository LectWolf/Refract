use std::sync::{Arc, LazyLock};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep, timeout};
use tokio_tungstenite::{Connector, connect_async_tls_with_config, tungstenite::Message};

use super::{AppState, Duration, Event, QQ_HTTP, Settings, Utc, ingest_event};

const GATEWAY_URL: &str = "https://api.sgroup.qq.com/gateway/bot";
const GROUP_INTENTS: u64 = (1 << 24) | (1 << 25);

#[allow(deprecated)]
static TLS: LazyLock<Arc<rustls::ClientConfig>> = LazyLock::new(|| {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("QQ gateway TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth(),
    )
});

#[derive(Default)]
struct Session {
    id: Option<String>,
    sequence: Option<u64>,
}

pub(super) fn same_connection(left: &Settings, right: &Settings) -> bool {
    left.use_gateway == right.use_gateway
        && left.app_id == right.app_id
        && left.app_secret == right.app_secret
}

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut previous = Settings::default();
        let mut session = Session::default();
        let mut retry = Duration::from_secs(2);
        loop {
            let settings = state.records.read().await.site_settings.qq_rewards.clone();
            if !same_connection(&previous, &settings) {
                session = Session::default();
                retry = Duration::from_secs(2);
                previous = settings.clone();
            }
            if !settings.use_gateway || settings.app_id.is_empty() || settings.app_secret.is_empty()
            {
                sleep(Duration::from_secs(2)).await;
                continue;
            }
            let reason = listen(&state, &settings, &mut session).await;
            let was_online = state
                .qq_rewards
                .gateway_online
                .lock()
                .await
                .take()
                .is_some();
            if reason == "settings changed" {
                continue;
            }
            if was_online {
                retry = Duration::from_secs(2);
            }
            tracing::warn!(
                reason,
                retry_seconds = retry.as_secs(),
                "QQ event gateway disconnected"
            );
            sleep(retry).await;
            retry = (retry * 2).min(Duration::from_secs(30));
        }
    });
}

async fn listen(state: &AppState, settings: &Settings, session: &mut Session) -> &'static str {
    let Ok(token) = state.qq_rewards.access_token(settings).await else {
        return "token request failed";
    };
    let token = format!("QQBot {token}");
    let Ok(response) = QQ_HTTP
        .get(GATEWAY_URL)
        .header("Authorization", &token)
        .send()
        .await
    else {
        return "gateway discovery failed";
    };
    if !response.status().is_success() {
        tracing::warn!(status = %response.status(), "QQ gateway discovery was rejected");
        return "gateway discovery rejected";
    }
    let Ok(discovery) = response.json::<Value>().await else {
        return "invalid discovery response";
    };
    let Some(url) = discovery["url"]
        .as_str()
        .and_then(|url| reqwest::Url::parse(url).ok())
        .filter(|url| {
            url.scheme() == "wss"
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
    else {
        return "invalid gateway address";
    };
    let Ok(Ok((mut socket, _))) = timeout(
        Duration::from_secs(8),
        connect_async_tls_with_config(
            url.as_str(),
            None,
            false,
            Some(Connector::Rustls(TLS.clone())),
        ),
    )
    .await
    else {
        return "WebSocket connection failed";
    };
    let Ok(Some(Ok(Message::Text(hello)))) = timeout(Duration::from_secs(8), socket.next()).await
    else {
        return "gateway hello missing";
    };
    let Some(heartbeat_ms) = serde_json::from_str::<Value>(&hello)
        .ok()
        .filter(|hello| hello["op"] == 10)
        .and_then(|hello| hello["d"]["heartbeat_interval"].as_u64())
        .filter(|ms| (1_000..=120_000).contains(ms))
    else {
        return "invalid gateway hello";
    };
    let auth = match (&session.id, session.sequence) {
        (Some(id), Some(sequence)) => json!({ "op": 6, "d": {
            "token": token, "session_id": id, "seq": sequence,
        }}),
        _ => json!({ "op": 2, "d": { "token": token, "intents": GROUP_INTENTS, "shard": [0, 1] }}),
    };
    if socket
        .send(Message::Text(auth.to_string().into()))
        .await
        .is_err()
    {
        return "gateway authentication send failed";
    }

    let heartbeat = Duration::from_millis(heartbeat_ms);
    let mut beats = interval_at(Instant::now() + heartbeat, heartbeat);
    beats.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut settings_poll = tokio::time::interval(Duration::from_secs(2));
    let mut pending_ack = false;
    let mut authenticated = false;
    let auth_deadline = sleep(Duration::from_secs(15));
    tokio::pin!(auth_deadline);
    loop {
        let send_heartbeat = tokio::select! {
            _ = settings_poll.tick() => {
                if !same_connection(settings, &state.records.read().await.site_settings.qq_rewards) {
                    return "settings changed";
                }
                continue;
            }
            _ = &mut auth_deadline, if !authenticated => return "gateway authentication timed out",
            _ = beats.tick() => {
                if pending_ack {
                    return "gateway heartbeat timed out";
                }
                true
            }
            message = socket.next() => {
                let Some(Ok(message)) = message else { return "gateway connection lost"; };
                let raw = match message {
                    Message::Text(raw) => raw,
                    Message::Close(frame) => {
                        let code = frame.map(|frame| u16::from(frame.code));
                        if matches!(code, Some(4003..=4005 | 4007 | 4009 | 4900..=4913)) {
                            *session = Session::default();
                        }
                        tracing::debug!(?code, "QQ gateway closed the WebSocket");
                        return "gateway closed connection";
                    }
                    _ => continue,
                };
                let Ok(mut packet) = serde_json::from_str::<Value>(&raw) else { continue; };
                match packet["op"].as_u64() {
                    Some(0) => {
                        let kind = packet["t"].as_str().unwrap_or_default();
                        if kind == "READY" {
                            session.id = packet["d"]["session_id"].as_str().map(str::to_owned);
                        }
                        if matches!(kind, "READY" | "RESUMED") {
                            authenticated = true;
                            *state.qq_rewards.gateway_online.lock().await = Some(settings.clone());
                            tracing::info!(resumed = kind == "RESUMED", "QQ event gateway connected");
                        } else if matches!(kind, "GROUP_JOIN_REQUEST" | "GROUP_AT_MESSAGE_CREATE"
                            | "GROUP_MEMBER_ADD" | "GROUP_MEMBER_REMOVE" | "GROUP_DEL_ROBOT" | "GROUP_ADD_ROBOT")
                        {
                            let raw = packet.take();
                            let sequence = raw["s"].as_u64();
                            if let Ok(event) = serde_json::from_value::<Event>(raw)
                                && ingest_event(state, settings, event, Utc::now().timestamp()).await.is_err()
                            {
                                return "group event could not be saved";
                            }
                            session.sequence = sequence.or(session.sequence);
                            continue;
                        }
                        session.sequence = packet["s"].as_u64().or(session.sequence);
                        continue;
                    }
                    Some(1) => true,
                    Some(7) => return "gateway requested reconnect",
                    Some(9) => {
                        if packet["d"] != true {
                            *session = Session::default();
                        }
                        return "gateway invalidated session";
                    }
                    Some(11) => { pending_ack = false; continue; }
                    _ => continue,
                }
            }
        };
        if send_heartbeat {
            let message = json!({ "op": 1, "d": session.sequence });
            if socket
                .send(Message::Text(message.to_string().into()))
                .await
                .is_err()
            {
                return "gateway heartbeat send failed";
            }
            pending_ack = true;
        }
    }
}
