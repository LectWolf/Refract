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
    ProfileKind, UpstreamAccountRuntime, UpstreamCall, UpstreamDriver,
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
    };
    let call = || UpstreamCall {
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
    };

    let raw_req = Bytes::from_static(
        br#"{"model":"claude-haiku-5.5","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let res = driver
        .send_chat_stream(
            &runtime,
            UpstreamCall {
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
    };

    // 1) FastPath: OpenAiChat -> OpenAiChat zero-copy passthrough + Tap audit
    let chat_req = Bytes::from_static(
        br#"{"model":"deepseek-v4-flash","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let mut fast = driver
        .send_chat_stream(
            &runtime,
            UpstreamCall {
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
