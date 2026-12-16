use std::sync::Arc;

use bytes::Bytes;
use futures_util::StreamExt;
use refract_codec::DecodeContext;
use refract_ir::{
    CapabilityFlags, ErrorKind, ExecutionPath, FirstByteBarrier, Protocol, ProtocolEndpointConfig,
    RetryDisposition,
};
use refract_upstream::{
    AccountCredential, AccountProxyConfig, CredentialManager, HttpClientPool, HttpOAuthRefresher,
    OAuthProvider, OAuthTokenState, ProfileKind, UpstreamAccountRuntime, UpstreamCall,
    UpstreamDriver, antigravity,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[tokio::test]
async fn interrupted_stream_fails_over_only_before_output() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for output in [
            "",
            "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
        ] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            assert!(socket.read(&mut request).await.unwrap() > 0);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n{output}"
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        }
    });

    let credentials = Arc::new(CredentialManager::new(Arc::new(
        HttpOAuthRefresher::default(),
    )));
    credentials
        .upsert(
            "stream-test",
            AccountCredential::ApiKey {
                key: "test".into(),
                header_style: None,
            },
        )
        .await;
    let driver = UpstreamDriver::new(Arc::new(HttpClientPool::default()), credentials);
    let runtime = UpstreamAccountRuntime {
        public_only: false,
        account_id: "stream-test".into(),
        endpoint: ProtocolEndpointConfig::new(format!("http://{addr}"))
            .with_enabled_protocol(Protocol::OpenAiChat),
        capabilities: CapabilityFlags::default(),
        proxy: AccountProxyConfig::Direct,
        profile: ProfileKind::Generic,
        device: refract_upstream::transport::DeviceProfile::default(),
    };
    let call = || UpstreamCall {
        receipt_hook: None,
        ingress: Protocol::OpenAiChat,
        upstream: Protocol::OpenAiChat,
        execution_path: ExecutionPath::FastPath,
        model: "test".into(),
        raw_body: Bytes::from_static(
            br#"{"model":"test","stream":true,"messages":[{"role":"user","content":"hello"}]}"#,
        ),
        extra_headers: Vec::new(),
        path_suffix: None,
    };
    let decode = DecodeContext::default();
    let Err(early) = driver.send_chat_stream(&runtime, call(), &decode).await else {
        panic!("a body interrupted before output must fail before committing the response");
    };
    assert!(early.message.contains("HTTP/1.1 stream read error"));
    assert_eq!(
        early.retry_disposition(FirstByteBarrier::PreFirstByte),
        RetryDisposition::FailoverNextAccount
    );

    let mut output = driver
        .send_chat_stream(&runtime, call(), &decode)
        .await
        .unwrap();
    assert!(output.stream.next().await.unwrap().is_ok());
    let late = output.stream.next().await.unwrap().unwrap_err();
    assert_eq!(late.kind, ErrorKind::StreamInterrupted);
    let audit = output.audit_rx.await.unwrap();
    assert_eq!(
        late.retry_disposition(audit.barrier),
        RetryDisposition::PostFirstByteFatal
    );
}

#[tokio::test]
async fn driver_maps_503_api_error_for_pre_first_byte_failover() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = sock.read(&mut buf).await;
        let body = r#"{"error":{"message":"Service temporarily unavailable","type":"api_error"}}"#;
        let resp = format!(
            "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
    });

    let creds = Arc::new(CredentialManager::new(Arc::new(
        HttpOAuthRefresher::default(),
    )));
    creds
        .upsert(
            "acc_pri",
            AccountCredential::ApiKey {
                key: "sk-test".into(),
                header_style: None,
            },
        )
        .await;
    let driver = UpstreamDriver::new(Arc::new(HttpClientPool::default()), creds);
    let runtime = UpstreamAccountRuntime {
        public_only: false,
        account_id: "acc_pri".into(),
        endpoint: ProtocolEndpointConfig::new(format!("http://{addr}"))
            .with_enabled_protocol(Protocol::AnthropicMessages),
        capabilities: CapabilityFlags::default(),
        proxy: AccountProxyConfig::Direct,
        profile: ProfileKind::Generic,
        device: refract_upstream::transport::DeviceProfile::default(),
    };

    let raw_req = Bytes::from_static(
        br#"{"model":"claude-haiku-5.5","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let res = driver
        .send_chat_stream(
            &runtime,
            UpstreamCall {
                receipt_hook: None,
                ingress: Protocol::AnthropicMessages,
                upstream: Protocol::AnthropicMessages,
                execution_path: ExecutionPath::FastPath,
                model: "claude-haiku-5.5".into(),
                raw_body: raw_req,
                extra_headers: Vec::new(),
                path_suffix: None,
            },
            &DecodeContext::default(),
        )
        .await;

    let err = match res {
        Ok(_) => panic!("expected 503 error"),
        Err(e) => e,
    };
    assert_eq!(err.kind, ErrorKind::UpstreamUnavailable);
    assert_eq!(err.http_status, 503);
    assert_eq!(err.upstream_type.as_deref(), Some("api_error"));
    assert_eq!(
        err.retry_disposition(FirstByteBarrier::PreFirstByte),
        RetryDisposition::FailoverNextAccount
    );
}

#[tokio::test]
async fn driver_executes_fast_path_and_cross_protocol_ir_path_streams() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let sse = concat!(
                "data: {\"id\":\"chat_1\",\"object\":\"chat.completion.chunk\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"OK\"}}]}\n\n",
                "data: {\"id\":\"chat_1\",\"object\":\"chat.completion.chunk\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":20,\"prompt_tokens_details\":{\"cached_tokens\":5},\"completion_tokens\":3}}\n\n",
                "data: [DONE]\n\n"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse.len(),
                sse
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let creds = Arc::new(CredentialManager::new(Arc::new(
        HttpOAuthRefresher::default(),
    )));
    creds
        .upsert(
            "acc_1",
            AccountCredential::ApiKey {
                key: "sk-test".into(),
                header_style: None,
            },
        )
        .await;
    let driver = UpstreamDriver::new(Arc::new(HttpClientPool::default()), creds);
    let runtime = UpstreamAccountRuntime {
        public_only: false,
        account_id: "acc_1".into(),
        endpoint: ProtocolEndpointConfig::new(format!("http://{addr}"))
            .with_enabled_protocol(Protocol::OpenAiChat),
        capabilities: CapabilityFlags::default(),
        proxy: AccountProxyConfig::Direct,
        profile: ProfileKind::Generic,
        device: refract_upstream::transport::DeviceProfile::default(),
    };

    // 1) FastPath: OpenAiChat -> OpenAiChat zero-copy passthrough + Tap audit
    let chat_req = Bytes::from_static(
        br#"{"model":"deepseek-v4-flash","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let mut fast = driver
        .send_chat_stream(
            &runtime,
            UpstreamCall {
                receipt_hook: None,
                ingress: Protocol::OpenAiChat,
                upstream: Protocol::OpenAiChat,
                execution_path: ExecutionPath::FastPath,
                model: "deepseek-v4-flash".into(),
                raw_body: chat_req,
                extra_headers: Vec::new(),
                path_suffix: None,
            },
            &DecodeContext::default(),
        )
        .await
        .unwrap();

    let mut fast_bytes = Vec::new();
    while let Some(chunk) = fast.stream.next().await {
        fast_bytes.extend_from_slice(&chunk.unwrap());
    }
    let fast_text = String::from_utf8(fast_bytes).unwrap();
    assert!(fast_text.contains("data: [DONE]"));
    let fast_audit = fast.audit_rx.await.unwrap();
    assert_eq!(fast_audit.usage.uncached_input_tokens, 15);
    assert_eq!(fast_audit.usage.cache_read_tokens, 5);
    assert_eq!(fast_audit.usage.output_tokens, 3);
    assert!(fast_audit.barrier.is_committed());

    // 2) IrPath: Anthropic client -> OpenAiChat upstream
    let anth_req = Bytes::from_static(
        br#"{"model":"deepseek-v4-flash","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let mut ir = driver
        .send_chat_stream(
            &runtime,
            UpstreamCall {
                receipt_hook: None,
                ingress: Protocol::AnthropicMessages,
                upstream: Protocol::OpenAiChat,
                execution_path: ExecutionPath::IrPath,
                model: "deepseek-v4-flash".into(),
                raw_body: anth_req,
                extra_headers: Vec::new(),
                path_suffix: None,
            },
            &DecodeContext::default(),
        )
        .await
        .unwrap();

    let mut ir_bytes = Vec::new();
    while let Some(chunk) = ir.stream.next().await {
        ir_bytes.extend_from_slice(&chunk.unwrap());
    }
    let ir_text = String::from_utf8(ir_bytes).unwrap();
    assert!(ir_text.contains("event: message_start"));
    assert!(ir_text.contains("event: content_block_delta"));
    assert!(ir_text.contains("event: message_stop"));
    let ir_audit = ir.audit_rx.await.unwrap();
    assert_eq!(ir_audit.usage.uncached_input_tokens, 15);
    assert_eq!(ir_audit.usage.cache_read_tokens, 5);
    assert_eq!(ir_audit.usage.output_tokens, 3);
}

/// One-shot HTTP/1.1 server: captures the raw request and answers with `reply`.
async fn antigravity_harness(
    reply: &'static str,
) -> (String, tokio::sync::oneshot::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (captured_tx, captured_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let read = socket.read(&mut buf).await.unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buf[..read]);
            let text = String::from_utf8_lossy(&request).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|value| value.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if body.len() >= length {
                    break;
                }
            }
        }
        let _ = captured_tx.send(String::from_utf8_lossy(&request).to_string());
        socket.write_all(reply.as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();
    });
    (format!("http://{addr}"), captured_rx)
}

async fn antigravity_runtime(base_url: String) -> (UpstreamDriver, UpstreamAccountRuntime) {
    let credentials = Arc::new(CredentialManager::new(Arc::new(
        HttpOAuthRefresher::default(),
    )));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    credentials
        .upsert(
            "ag-account",
            AccountCredential::OAuth {
                provider: OAuthProvider::Antigravity,
                state: OAuthTokenState {
                    access_token: "ag-access".into(),
                    refresh_token: "ag-refresh".into(),
                    expires_at_epoch_secs: now + 3600,
                    account_id: None,
                    token_url: antigravity::TOKEN_URL.into(),
                    client_id: Some("fixture-client".into()),
                    email: None,
                    plan_type: None,
                    subscription_expires_at: None,
                    project_id: Some("proj-1".into()),
                    device_os: Some("windows".into()),
                    device_arch: Some("amd64".into()),
                },
            },
        )
        .await;
    let driver = UpstreamDriver::new(Arc::new(HttpClientPool::default()), credentials);
    let runtime = UpstreamAccountRuntime {
        public_only: false,
        account_id: "ag-account".into(),
        endpoint: ProtocolEndpointConfig::new(base_url)
            .with_enabled_protocol(Protocol::GeminiGenAi),
        capabilities: CapabilityFlags::default(),
        proxy: AccountProxyConfig::Direct,
        profile: ProfileKind::Generic,
        device: refract_upstream::transport::DeviceProfile::default(),
    };
    (driver, runtime)
}

#[tokio::test]
async fn antigravity_non_stream_uses_v1internal_envelope_and_unwraps_response() {
    let inner = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"ok"}]}}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":1,"totalTokenCount":4}}"#;
    let reply = Box::leak(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{{\"response\":{inner},\"responseId\":\"r1\",\"modelVersion\":\"gemini-2.5-pro\"}}",
            format!("{{\"response\":{inner},\"responseId\":\"r1\",\"modelVersion\":\"gemini-2.5-pro\"}}").len()
        )
        .into_boxed_str(),
    );
    let (base_url, captured_rx) = antigravity_harness(reply).await;
    let (driver, runtime) = antigravity_runtime(base_url).await;

    let outcome = driver
        .send_chat_non_stream(
            &runtime,
            UpstreamCall {
                receipt_hook: None,
                ingress: Protocol::GeminiGenAi,
                upstream: Protocol::GeminiGenAi,
                execution_path: ExecutionPath::FastPath,
                model: "gemini-2.5-pro".into(),
                raw_body: Bytes::from_static(
                    br#"{"contents":[{"role":"user","parts":[{"text":"hello"}]}]}"#,
                ),
                extra_headers: Vec::new(),
                path_suffix: None,
            },
            &DecodeContext::default(),
        )
        .await
        .unwrap();

    let body: serde_json::Value = serde_json::from_slice(&outcome.body).unwrap();
    assert!(body.get("response").is_none(), "response envelope leaked downstream");
    assert_eq!(body["candidates"][0]["content"]["parts"][0]["text"], "ok");
    assert_eq!(outcome.usage.uncached_input_tokens, 3);
    assert_eq!(outcome.usage.output_tokens, 1);

    let captured = captured_rx.await.unwrap();
    assert!(captured.starts_with("POST /v1internal:generateContent "), "{captured}");
    let lower = captured.to_lowercase();
    assert!(lower.contains("user-agent: antigravity/"), "{captured}");
    assert!(lower.contains("windows/amd64"), "{captured}");
    assert!(lower.contains("x-goog-api-client: google-cloud-sdk vscode_cloudshelleditor/0.1"), "{captured}");
    assert!(lower.contains("client-metadata:"), "{captured}");
    assert!(lower.contains(r#""idetype":"antigravity""#), "{captured}");
    assert!(lower.contains(r#""platform":"windows""#), "{captured}");
    assert!(lower.contains("authorization: bearer ag-access"), "{captured}");

    let envelope: serde_json::Value =
        serde_json::from_str(captured.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(envelope["project"], "proj-1");
    assert_eq!(envelope["userAgent"], "antigravity");
    assert_eq!(envelope["requestType"], "agent");
    assert_eq!(envelope["model"], "gemini-2.5-pro");
    assert!(envelope["requestId"].as_str().unwrap().starts_with("agent-"));
    assert_eq!(envelope["request"]["contents"][0]["parts"][0]["text"], "hello");
    assert!(envelope["request"].get("sessionId").is_some());
}

#[tokio::test]
async fn antigravity_stream_targets_sse_action_and_strips_envelope() {
    let payload = concat!(
        "data: {\"response\":{\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"hi\"}]}}]}}\n\n",
        "data: {\"response\":{\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"!\"}]}}]}}\n\n",
    );
    let reply = Box::leak(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
        .into_boxed_str(),
    );
    let (base_url, captured_rx) = antigravity_harness(reply).await;
    let (driver, runtime) = antigravity_runtime(base_url).await;

    let mut output = driver
        .send_chat_stream(
            &runtime,
            UpstreamCall {
                receipt_hook: None,
                ingress: Protocol::GeminiGenAi,
                upstream: Protocol::GeminiGenAi,
                execution_path: ExecutionPath::FastPath,
                model: "gemini-2.5-pro".into(),
                raw_body: Bytes::from_static(
                    br#"{"contents":[{"role":"user","parts":[{"text":"hello"}]}]}"#,
                ),
                extra_headers: Vec::new(),
                path_suffix: None,
            },
            &DecodeContext::default(),
        )
        .await
        .unwrap();

    let mut text = String::new();
    while let Some(chunk) = output.stream.next().await {
        text.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
    }
    assert!(!text.contains("\"response\""), "envelope leaked into the SSE stream: {text}");
    assert_eq!(text.matches("data: ").count(), 2);
    assert!(text.contains(r#""text":"hi""#));
    assert!(text.contains(r#""text":"!""#));

    let captured = captured_rx.await.unwrap();
    assert!(
        captured.starts_with("POST /v1internal:streamGenerateContent?alt=sse "),
        "{captured}"
    );
    let lower = captured.to_lowercase();
    assert!(lower.contains("accept: text/event-stream"), "{captured}");
}

/// The transport must make every request look like it came from the account's
/// pinned machine: same UA, originator/version pair, no compression we cannot decode.
#[tokio::test]
async fn device_identity_is_applied_to_upstream_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(tokio::sync::Mutex::new(String::new()));
    let recorder = seen.clone();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = vec![0u8; 4096];
        let read = socket.read(&mut buffer).await.unwrap();
        let request = String::from_utf8_lossy(&buffer[..read]).to_string();
        *recorder.lock().await = request;
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();
    });

    let credentials = Arc::new(CredentialManager::new(Arc::new(
        HttpOAuthRefresher::default(),
    )));
    credentials
        .upsert(
            "device-test",
            AccountCredential::ApiKey {
                key: "test".into(),
                header_style: None,
            },
        )
        .await;
    let driver = UpstreamDriver::new(Arc::new(HttpClientPool::default()), credentials);
    let runtime = UpstreamAccountRuntime {
        public_only: false,
        account_id: "device-test".into(),
        endpoint: ProtocolEndpointConfig::new(format!("http://{addr}"))
            .with_enabled_protocol(Protocol::OpenAiResponses),
        capabilities: CapabilityFlags::default(),
        proxy: AccountProxyConfig::Direct,
        profile: ProfileKind::CodexCli,
        device: refract_upstream::transport::DeviceProfile {
            os: "macOS 15.1".into(),
            arch: "aarch64".into(),
            terminal: "iTerm.app".into(),
            cli_version: "0.181.2".into(),
        },
    };
    let call = UpstreamCall {
        receipt_hook: None,
        ingress: Protocol::OpenAiResponses,
        upstream: Protocol::OpenAiResponses,
        execution_path: ExecutionPath::FastPath,
        model: "test".into(),
        raw_body: Bytes::from_static(br#"{"model":"test","stream":true,"input":"hi"}"#),
        extra_headers: Vec::new(),
        path_suffix: None,
    };
    let decoded = driver
        .send_chat_stream(&runtime, call, &DecodeContext::default())
        .await
        .expect("the mocked upstream accepts the request");

    let request = seen.lock().await.clone();
    let lowered = request.to_ascii_lowercase();
    assert!(
        lowered.contains("user-agent: codex-tui/0.181.2 (macos 15.1; aarch64) iterm.app"),
        "{request}"
    );
    assert!(lowered.contains("originator: codex-tui"), "{request}");
    assert!(lowered.contains("version: 0.181.2"), "{request}");
    // The client cannot decode gzip/brotli, so it must not ask for them.
    assert!(!lowered.contains("accept-encoding: gzip"), "{request}");
    assert!(lowered.contains("accept-encoding: identity"), "{request}");
    drop(decoded);
}
