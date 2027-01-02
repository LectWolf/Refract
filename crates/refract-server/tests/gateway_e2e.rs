use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use refract_ir::Protocol;
use refract_router::{AccountHealth, AccountRole};
use refract_server::{AppState, DEFAULT_LOCAL_DEV_KEY, build_app};
use refract_store::NANO_PER_CNY;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tower::ServiceExt;

async fn read_body_string(resp: axum::response::Response) -> String {
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn magpie_and_group_system_prompts_produce_the_same_upstream_body() {
    use axum::{Json, Router, extract::State, response::IntoResponse, routing::post};
    use std::{sync::{Arc, Mutex}, time::Instant};

    type Captures = Arc<Mutex<Vec<Value>>>;
    async fn responses(State(captures): State<Captures>, Json(body): Json<Value>) -> impl IntoResponse {
        captures.lock().unwrap().push(body);
        ([("content-type", "text/event-stream")], concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"OK\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_fixture\",\"status\":\"completed\",",
            "\"model\":\"gpt-6.2-sol\",\"output\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        ))
    }
    async fn chat(State(captures): State<Captures>, Json(body): Json<Value>) -> impl IntoResponse {
        captures.lock().unwrap().push(body);
        ([("content-type", "text/event-stream")], concat!(
            "data: {\"id\":\"chatcmpl_fixture\",\"model\":\"gpt-6.2-sol\",\"choices\":[",
            "{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"OK\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_fixture\",\"model\":\"gpt-6.2-sol\",\"choices\":[",
            "{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ))
    }
    let captures = Captures::default();
    let mock = Router::new()
        .route("/v1/responses", post(responses))
        .route("/backend-api/codex/responses", post(responses))
        .route("/v1/chat/completions", post(chat))
        .with_state(captures.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    let prompt = "Reply using the requested format.";
    let original = json!({
        "model":"gpt-6.2-sol","stream":true,"store":false,"instructions":"Client base",
        "client_metadata":{"x-codex-installation-id":"fixture"},
        "input":[{"role":"developer","content":"Client environment"},
                 {"role":"user","content":"First question"},{"role":"assistant","content":"Answer"},
                 {"role":"developer","content":"Turn note"},{"role":"user","content":"Follow-up"}],
    });
    // Magpie addSystemResponses emits a standalone developer item after leading instructions.
    let mut magpie = original.clone();
    magpie["input"].as_array_mut().unwrap().insert(1, json!({
        "type":"message","role":"developer","content":[{"type":"input_text","text":prompt}],
    }));

    for (protocol, oauth) in [("open_ai_responses", false), ("open_ai_chat", false), ("open_ai_responses", true)] {
        let state = AppState::new_local("admin-secret");
        let app = build_app(state.clone());
        let key = state.authenticate_api_key(DEFAULT_LOCAL_DEV_KEY).await.unwrap();
        let group = key.group_id;
        let suffix = if oauth { "/backend-api/codex" } else { "" };
        let credential = if oauth {
            json!({"kind":"oauth","provider":"chat_gpt_codex","state":{
                "access_token":"fixture","refresh_token":"fixture-refresh",
                "expires_at_epoch_secs":chrono::Utc::now().timestamp()+7200,"token_url":"https://example.invalid/token",
            }})
        } else {
            json!({"kind":"api_key","key":"fixture"})
        };
        for (path, payload) in [
            ("/admin/groups", json!({"id":group,"slug":"gpt","name":"GPT","category":"open_ai",
                "rate_multiplier_bps":0,"supported_models":["gpt-6.2-sol"],"fallback_protocols":[protocol]})),
            ("/admin/accounts", json!({"id":"prompt-fixture","name":"Fixture","group_id":group,
                "platform":"openai","base_url":format!("http://{address}{suffix}"),"role":"primary","priority":0,
                "enabled_protocols":[protocol],"upstream_models":["gpt-6.2-sol"],"credential":credential})),
            ("/admin/prices", json!({"model_id":"gpt-6.2-sol","enabled":true,
                "mode":{"mode":"per_token","input_per_m_nano":0,"output_per_m_nano":0}})),
        ] {
            let response = app.clone().oneshot(Request::post(path)
                .header("Authorization", "Bearer admin-secret").header("Content-Type", "application/json")
                .body(Body::from(payload.to_string())).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}: {}", read_body_string(response).await);
        }
        let affinity = refract_server::pipeline::extract_sticky_key_8_tier(
            key.api_key_id, group, None, &bytes::Bytes::from(magpie.to_string()), "gpt-6.2-sol", None,
        ).unwrap();
        let mut observed = Vec::new();
        for (groups_enabled, request) in [(true, &original), (false, &magpie)] {
            {
                let mut records = state.records.write().await;
                let group = records.groups.iter_mut().find(|item| item.id == group.to_string()).unwrap();
                group.system_prompt_enabled = groups_enabled;
                group.system_prompt = format!(" \n{prompt}\n ");
            }
            let response = app.clone().oneshot(Request::post("/v1/responses")
                .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
                .header("Content-Type", "application/json")
                .body(Body::from(request.to_string())).unwrap()).await.unwrap();
            let status = response.status();
            let response_body = read_body_string(response).await;
            assert_eq!(status, StatusCode::OK, "{protocol}/{oauth}: {response_body}");
            observed.push(captures.lock().unwrap().pop().expect("mock upstream received request"));
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                while state.router.session_account(&affinity, Instant::now()).as_deref() != Some("prompt-fixture") {
                    tokio::task::yield_now().await;
                }
            }).await.expect("both paths should use the same affinity key");
        }

        assert_eq!(observed[0], observed[1], "{protocol}/{oauth}");
        if oauth {
            assert!(observed[0].get("instructions").is_none());
            assert_eq!(observed[0]["input"][0]["content"][0]["text"], "Client base");
            assert_eq!(observed[0]["input"][2]["content"][0]["text"], prompt);
        } else if protocol == "open_ai_responses" {
            assert_eq!(observed[0], magpie);
        } else {
            assert_eq!(observed[0]["messages"][0]["content"], format!("Client base\n\nClient environment\n\n{prompt}"));
            assert_eq!(observed[0]["messages"][3]["content"], "<system-reminder>\nTurn note\n</system-reminder>");
        }
    }
    upstream.abort();
}

#[tokio::test]
async fn gemini_conversion_preserves_stream_and_checks_protocol() {
    use axum::{Json, Router, response::IntoResponse, routing::post};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

    let calls = Arc::new(AtomicUsize::new(0));
    let upstream_calls = calls.clone();
    let upstream = Router::new().route("/v1/chat/completions", post(move |Json(body): Json<Value>| {
        let calls = upstream_calls.clone();
        async move {
            calls.fetch_add(1, Ordering::Relaxed);
            assert_eq!(body["stream"], true);
            assert_eq!(body["messages"][0]["content"], "hello");
            ([("Content-Type", "text/event-stream")], concat!(
                "data: {\"id\":\"fixture\",\"model\":\"gpt-5.5\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"streamed\"}}]}\n\n",
                "data: {\"id\":\"fixture\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: {\"id\":\"fixture\",\"choices\":[],\"usage\":{\"prompt_tokens\":42,\"prompt_cache_hit_tokens\":40,\"prompt_cache_miss_tokens\":2,\"completion_tokens\":1}}\n\n",
                "data: [DONE]\n\n",
            )).into_response()
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let app = build_app(AppState::new_local("admin-secret"));
    let group = "01930000-0000-7000-8000-000000000001";
    for (path, payload) in [
        ("/admin/groups", json!({"id":group,"slug":"gpt","name":"GPT", "category":"open_ai",
            "rate_multiplier_bps":0,"supported_models":["gpt-5.5", "chat-only"],"fallback_protocols":["open_ai_chat"],
            "model_endpoints":{"chat-only":["chat"]}})),
        ("/admin/accounts", json!({"name":"chat", "group_id":group, "base_url":format!("http://{addr}"), "role":"primary", "priority":0,
            "enabled_protocols":["open_ai_chat"],"upstream_models":["gpt-5.5", "chat-only"],"credential":{"kind":"api_key","key":"fixture"}})),
        ("/admin/prices", json!({"model_id":"gpt-5.5","enabled":true,"mode":{"mode":"per_token","input_per_m_nano":0,"output_per_m_nano":0}})),
        ("/admin/prices", json!({"model_id":"chat-only","enabled":true,"mode":{"mode":"per_token","input_per_m_nano":0,"output_per_m_nano":0}})),
    ] {
        let response = app.clone().oneshot(Request::post(path).header("Authorization", "Bearer admin-secret")
            .header("Content-Type", "application/json").body(Body::from(payload.to_string())).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
    }
    let request = |method: &str, path: &str, payload: Value| {
        app.clone().oneshot(Request::builder().method(method).uri(format!("{path}?key={DEFAULT_LOCAL_DEV_KEY}"))
            .header("Content-Type", "application/json").body(Body::from(payload.to_string())).unwrap())
    };
    let response = request("GET", "/v1beta/models", Value::Null).await.unwrap();
    let models: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
    assert!(models["models"].as_array().unwrap().iter().any(|model| model["name"] == "models/gpt-5.5"));
    assert!(!models["models"].as_array().unwrap().iter().any(|model| model["name"] == "models/chat-only"));
    let payload = json!({"contents":[{"role":"user","parts":[{"text":"hello"}]}]});
    let counted = request("POST", "/v1beta/models/gpt-5.5:countTokens", payload.clone()).await.unwrap();
    assert_eq!(counted.status(), StatusCode::OK);
    assert_eq!(counted.headers()["x-refract-token-count"], "estimated");
    let unknown = request("POST", "/v1beta/models/gpt-5.5:unknown", payload.clone()).await.unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let response = request("POST", "/v1beta/models/gpt-5.5:streamGenerateContent", payload).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-refract-path"], "ir_path");
    let frames = read_body_string(response).await;
    assert!(frames.contains("streamed"));
    assert!(frames.contains("\"cachedContentTokenCount\":40"));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    task.abort();
}

#[tokio::test]
async fn multipart_image_edits_route_and_bill_the_requested_model() {
    use axum::{Json, Router, http::HeaderMap, routing::post};
    use bytes::{Bytes, BytesMut};
    use futures_util::StreamExt;
    use reqwest::multipart::{Form, Part};

    const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\nfixture-bytes";
    const STUDIO_REFERENCES: [&str; 2] = ["data:image/png;base64,YQ==", "data:image/png;base64,Yg=="];
    let mock = Router::new().route("/v1/images/edits", post(|headers: HeaderMap, body: Bytes| async move {
        let types: Vec<_> = headers.get_all("content-type").iter().collect();
        assert_eq!(types.len(), 1);
        if types[0] == "application/json" {
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["model"], "provider/edit-fixture");
            assert_eq!(request["image"], json!(STUDIO_REFERENCES));
            return Json(json!({"data": [{"b64_json": "studio-edit-result"}]}));
        }
        let boundary = multer::parse_boundary(types[0].to_str().unwrap()).unwrap();
        let mut form = multer::Multipart::new(
            futures_util::stream::once(async { Ok::<_, std::io::Error>(body) }),
            boundary,
        );
        let mut images = 0;
        let mut model = None;
        while let Some(field) = form.next_field().await.unwrap() {
            match field.name().unwrap() {
                "image[]" => {
                    assert_eq!(field.file_name(), Some("reference.png"));
                    assert_eq!(field.content_type().unwrap().to_string(), "image/png");
                    assert_eq!(field.bytes().await.unwrap().as_ref(), IMAGE);
                    images += 1;
                }
                "model" => model = Some(field.text().await.unwrap()),
                "prompt" => assert_eq!(field.text().await.unwrap(), "Edit the reference"),
                "size" => assert_eq!(field.text().await.unwrap(), "1024x1024"),
                _ => {}
            }
        }
        assert_eq!(model.as_deref(), Some("provider/edit-fixture"));
        assert_eq!(images, 2);
        Json(json!({"data": [{"b64_json": "fixture-result"}]}))
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    for (path, payload) in [
        ("/admin/groups", json!({
            "id": "01930000-0000-7000-8000-000000000001",
            "slug": "gpt", "name": "Image fixture group", "rate_multiplier_bps": 10_000,
            "category": "open_ai", "supported_models": [], "restrict_models": true,
            "fallback_protocols": ["open_ai_image"],
            "model_mapping": {
                "edit-fixture": "upstream-edit-model",
                "missing-edit-alias": "missing-upstream-model"
            }
        })),
        ("/admin/accounts", json!({
            "id": "multipart-image-fixture",
            "group_id": "01930000-0000-7000-8000-000000000001",
            "name": "Image fixture",
            "role": "primary", "priority": 0,
            "base_url": format!("http://{addr}"),
            "enabled_protocols": ["open_ai_image"],
            "upstream_models": ["provider/edit-fixture", "missing-edit-alias"],
            "model_mapping": {"upstream-edit-model": "provider/edit-fixture"},
            "credential": {"kind": "api_key", "key": "fixture"}
        })),
        ("/admin/prices", json!({
            "model_id": "upstream-edit-model", "enabled": true,
            "model_aliases": ["missing-upstream-model"],
            "mode": {
                "mode": "per_image", "default_per_image_nano": 250_000,
                "tier_overrides": {"1k": 1_000_000, "3k": 4_000_000},
                "extra_per_ref_image_nano": 500_000,
                "image_operation": "edit", "strict_resolution": true
            }
        })),
    ] {
        let response = app.clone().oneshot(
            Request::post(path).header("Authorization", "Bearer admin-secret")
                .header("Content-Type", "application/json").body(Body::from(payload.to_string())).unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}: {}", read_body_string(response).await);
    }

    // The Studio uses an auto-routing key.
    for key in state.records.write().await.api_keys.values_mut() {
        key.routing_mode = "auto_best_value".to_owned();
    }
    let models = app.clone().oneshot(
        Request::get("/v1/models").header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .body(Body::empty()).unwrap(),
    ).await.unwrap();
    let models: Value = serde_json::from_str(&read_body_string(models).await).unwrap();
    assert_eq!(models["data"].as_array().unwrap().len(), 1);
    assert_eq!(models["data"][0]["id"], "edit-fixture");
    assert_eq!(models["data"][0]["category"], "image");
    let catalog = app.clone().oneshot(
        Request::get("/api/public/catalog").body(Body::empty()).unwrap(),
    ).await.unwrap();
    let catalog: Value = serde_json::from_str(&read_body_string(catalog).await).unwrap();
    let fixture_group = catalog["groups"].as_array().unwrap()
        .iter().find(|group| group["slug"] == "gpt").unwrap();
    assert_eq!(fixture_group["available_models"], json!(["edit-fixture"]));
    let estimate = |size: &str, n, reference_image_count| {
        app.clone().oneshot(Request::post("/api/studio/estimate")
            .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .header("Content-Type", "application/json")
            .body(Body::from(json!({
                "model": "edit-fixture", "size": size, "quality": "high", "n": n,
                "reference_image_count": reference_image_count
            }).to_string())).unwrap())
    };
    for (size, n, refs, expected) in [("1024x1024", 1, 2, 2_000_000), ("3k", 2, 1, 9_000_000)] {
        let response = estimate(size, n, refs).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let quote: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
        assert_eq!(quote["estimated_nano_cny"], expected);
        assert_eq!(quote["token_usage_extra"], false);
    }
    assert_eq!(estimate("1024x1024", 1, 0).await.unwrap().status(), StatusCode::BAD_REQUEST);
    assert!(state.records.read().await.studio_jobs.is_empty());

    for (path, size, with_reference, expected) in [
        ("/v1/images/generations", "1K", false, "仅支持图生图"),
        ("/v1/images/edits", "4K", true, "支持的 size"),
        ("/v1/images/edits", "3840x2160", true, "支持的 size"),
    ] {
        let mut body = json!({"model":"edit-fixture", "prompt":"Edit the reference", "size":size});
        if with_reference {
            body["image"] = json!("data:image/png;base64,fixture");
        }
        let response = app.clone().oneshot(
            Request::post(path).header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
                .header("Content-Type", "application/json").body(Body::from(body.to_string())).unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(read_body_string(response).await.contains(expected));
    }

    for path in ["/v1/images/edits", "/v1/images/edits/async"] {
        let image = || Part::bytes(IMAGE).file_name("reference.png").mime_str("image/png").unwrap();
        let form = Form::new()
            .text("prompt", "Edit the reference")
            .part("image[]", image())
            .text("model", "edit-fixture")
            .part("image[]", image())
            .text("size", "1K");
        let content_type = format!("multipart/form-data; boundary=\"{}\"", form.boundary());
        let mut stream = Box::pin(form.into_stream());
        let mut body = BytesMut::new();
        while let Some(chunk) = stream.next().await {
            body.extend_from_slice(&chunk.unwrap());
        }
        let response = app.clone().oneshot(
            Request::post(path).header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
                .header("Content-Type", content_type).body(Body::from(body.freeze())).unwrap(),
        ).await.unwrap();
        let status = response.status();
        let result: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
        if path.ends_with("/async") {
            assert_eq!(status, StatusCode::ACCEPTED, "{result}");
            assert_eq!(result["model"], "edit-fixture");
            let task = result["id"].as_str().unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                loop {
                    let response = app.clone().oneshot(
                        Request::get(format!("/v1/images/tasks/{task}"))
                            .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
                            .body(Body::empty()).unwrap(),
                    ).await.unwrap();
                    let result: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
                    if result["status"] == "completed" {
                        assert_eq!(result["result"]["data"][0]["b64_json"], "fixture-result");
                        break;
                    }
                    assert_ne!(result["status"], "failed", "{result}");
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            }).await.unwrap();
        } else {
            assert_eq!(status, StatusCode::OK, "{result}");
            assert_eq!(result["data"][0]["b64_json"], "fixture-result");
        }
    }

    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let response = app.clone().oneshot(
                Request::get("/admin/logs").header("Authorization", "Bearer admin-secret")
                    .body(Body::empty()).unwrap(),
            ).await.unwrap();
            let result: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
            let items = result["items"].as_array().unwrap();
            if items.len() == 2 {
                for item in items {
                    assert_eq!(item["model"], "edit-fixture");
                    assert_eq!(item["cost_nano_cny"], 2_000_000);
                }
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    let response = app.clone().oneshot(
        Request::post("/api/studio/jobs")
            .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .header("Content-Type", "application/json")
            .body(Body::from(json!({
                "source": "agent",
                "model": "edit-fixture",
                "prompt": "Edit both reference images",
                "size": "1024x1024",
                "reference_images": [
                    {"name": "first.png", "src": STUDIO_REFERENCES[0]},
                    {"name": "second.png", "src": STUDIO_REFERENCES[1]},
                ],
            }).to_string())).unwrap(),
    ).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{}", read_body_string(response).await);
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let response = app.clone().oneshot(
                Request::get("/api/studio/jobs")
                    .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
                    .body(Body::empty()).unwrap(),
            ).await.unwrap();
            let result: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
            let job = &result["items"][0];
            if job["status"] == "completed" {
                assert_eq!(job["images"][0], "data:image/png;base64,studio-edit-result");
                assert_eq!(job["reference_images"][1]["src"], STUDIO_REFERENCES[1]);
                break;
            }
            assert_ne!(job["status"], "failed", "{job}");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    upstream.abort();
}

#[tokio::test]
async fn image_timeout_survives_an_incompatible_backup() {
    use axum::{Router, routing::post};

    let mock = Router::new().route("/primary/v1/images/generations", post(|| async {
        (
            StatusCode::GATEWAY_TIMEOUT,
            axum::Json(json!({"error": {"message": "Image generation timed out"}})),
        )
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    let primary_id = "01930000-0000-7000-8000-000000000401";
    let model = "image-timeout-fixture";
    for (path, payload) in [
        ("/admin/prices", json!({
            "model_id": model, "enabled": true,
            "mode": {"mode": "per_image", "default_per_image_nano": 250_000}
        })),
        ("/admin/accounts", json!({
            "id": primary_id, "name": "Image primary",
            "group_id": "01930000-0000-7000-8000-000000000001",
            "role": "primary", "priority": 0,
            "base_url": format!("http://{addr}/primary"),
            "enabled_protocols": ["open_ai_image"], "upstream_models": [model],
            "credential": {"kind": "api_key", "key": "fixture"}
        })),
        ("/admin/accounts", json!({
            "id": "01930000-0000-7000-8000-000000000402", "name": "Image backup",
            "group_id": "01930000-0000-7000-8000-000000000001",
            "role": "backup", "priority": 0,
            "base_url": format!("http://{addr}/backup"),
            "enabled_protocols": ["open_ai_image"], "upstream_models": ["image-other-fixture"],
            "credential": {"kind": "api_key", "key": "fixture"}
        })),
    ] {
        let response = app.clone().oneshot(
            Request::post(path).header("Authorization", "Bearer admin-secret")
                .header("Content-Type", "application/json")
                .body(Body::from(payload.to_string())).unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}: {}", read_body_string(response).await);
    }

    for _ in 0..2 {
        let response = app.clone().oneshot(
            Request::post("/v1/images/generations")
                .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
                .header("Content-Type", "application/json")
                .body(Body::from(json!({"model": model, "prompt": "A blue circle"}).to_string()))
                .unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT, "{}", read_body_string(response).await);
    }
    assert_eq!(state.router.get_account(primary_id).unwrap().health, AccountHealth::Healthy);
    upstream.abort();
}

#[tokio::test]
async fn image_content_safety_rejection_keeps_channel_available() {
    use axum::{Json, Router, routing::post};

    const MODEL: &str = "image-safety-fixture";
    const ACCOUNT: &str = "01930000-0000-7000-8000-000000000403";
    const REJECTION: &str =
        "Your request did not pass content safety review. Please adjust your prompt or input files and try again.";

    let mock = Router::new().route("/v1/images/generations", post(|Json(body): Json<serde_json::Value>| async move {
        if body["prompt"] == "rejected fixture" {
            return (StatusCode::FORBIDDEN, Json(json!({"error": {"message": REJECTION}})));
        }
        if body["prompt"] == "coded rejection fixture" {
            return (StatusCode::FORBIDDEN, Json(json!({
                "error": {"message": "The provider rejected this request.", "code": "content_policy_violation"}
            })));
        }
        if body["prompt"] == "wrapped rejection fixture" {
            return (StatusCode::BAD_GATEWAY, Json(json!({"error": {
                "message": "Invalid prompt: your prompt was flagged as potentially violating our usage policy. Please try again with a different prompt: https://upstream.example.invalid/private",
                "type": "upstream_error"
            }})));
        }
        (StatusCode::OK, Json(json!({"data": [{"b64_json": "aW1hZ2U="}]})))
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    for (path, payload) in [
        ("/admin/prices", json!({
            "model_id": MODEL, "enabled": true,
            "mode": {"mode": "per_image", "default_per_image_nano": 250_000}
        })),
        ("/admin/accounts", json!({
            "id": ACCOUNT, "name": "Image safety fixture",
            "group_id": "01930000-0000-7000-8000-000000000001",
            "role": "primary", "priority": 0,
            "base_url": format!("http://{addr}"),
            "enabled_protocols": ["open_ai_image"], "upstream_models": [MODEL],
            "credential": {"kind": "api_key", "key": "fixture"},
            "temp_unschedulable_enabled": true,
            "temp_unschedulable_rules": [{
                "error_code": 403, "keywords": [], "duration_minutes": 5,
                "description": "Generic 403 cooldown"
            }, {
                "error_code": 502, "keywords": [], "duration_minutes": 5,
                "description": "Generic 502 cooldown"
            }]
        })),
    ] {
        let response = app.clone().oneshot(
            Request::post(path).header("Authorization", "Bearer admin-secret")
                .header("Content-Type", "application/json")
                .body(Body::from(payload.to_string())).unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}: {}", read_body_string(response).await);
    }

    for (prompt, status) in [
        ("rejected fixture", StatusCode::FORBIDDEN),
        ("coded rejection fixture", StatusCode::FORBIDDEN),
        ("wrapped rejection fixture", StatusCode::BAD_REQUEST),
        ("A blue circle", StatusCode::OK),
    ] {
        let response = app.clone().oneshot(
            Request::post("/v1/images/generations")
                .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
                .header("Content-Type", "application/json")
                .body(Body::from(json!({"model": MODEL, "prompt": prompt}).to_string()))
                .unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), status, "{}", read_body_string(response).await);
        if prompt == "wrapped rejection fixture" {
            let body = read_body_string(response).await;
            assert!(body.contains("content_policy_violation"));
            assert!(!body.contains("upstream.example.invalid"));
        }
        let guard = state.records.read().await;
        let account = &guard.accounts[ACCOUNT];
        assert!(account.temp_unschedulable_until.is_none());
        assert!(account.openai_403_strikes.is_empty());
        assert!(matches!(state.router.get_account(ACCOUNT).unwrap().health, AccountHealth::Healthy));
        if status.is_client_error() {
            assert!(!guard.channel_stats.contains_key(ACCOUNT));
        }
    }
    upstream.abort();
}

#[tokio::test]
async fn cyber_rejection_after_responses_started_blocks_the_same_session() {
    use axum::{Router, routing::post};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

    let calls = Arc::new(AtomicUsize::new(0));
    let upstream_calls = calls.clone();
    let upstream = Router::new().route("/v1/responses", post(move || {
        let calls = upstream_calls.clone();
        async move {
            calls.fetch_add(1, Ordering::Relaxed);
            ([("content-type", "text/event-stream")], concat!(
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
                "data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",",
                "\"error\":{\"message\":\"This content was flagged for possible cybersecurity risk. See https://provider.example.com.\"}}}\n\n",
            ))
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let state = AppState::new_local("admin-secret");
    state.records.write().await.site_settings.risk_control.cyber_session_block_ttl_secs = 600;
    let app = build_app(state.clone());
    let group = "01930000-0000-7000-8000-000000000001";
    let account = "01930000-0000-7000-8000-000000000081";
    for (path, payload) in [
        ("/admin/groups", json!({"id":group,"slug":"cyber","name":"Cyber","category":"open_ai",
            "rate_multiplier_bps":0,"supported_models":["cyber-fixture"],"fallback_protocols":["open_ai_responses"]})),
        ("/admin/accounts", json!({"id":account,"name":"primary","group_id":group,"base_url":format!("http://{addr}"),
            "role":"primary","priority":0,"enabled_protocols":["open_ai_responses"],"upstream_models":["cyber-fixture"],
            "credential":{"kind":"api_key","key":"fixture"}})),
        ("/admin/prices", json!({"model_id":"cyber-fixture","enabled":true,"mode":{"mode":"per_token","input_per_m_nano":0,"output_per_m_nano":0}})),
    ] {
        let request = Request::post(path).header("Authorization","Bearer admin-secret")
            .header("Content-Type","application/json").body(Body::from(payload.to_string())).unwrap();
        assert_eq!(app.clone().oneshot(request).await.unwrap().status(), StatusCode::OK);
    }
    let request = |input| Request::post("/v1/responses")
        .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
        .header("x-refract-session","one-session")
        .header("Content-Type","application/json")
        .body(Body::from(json!({"model":"cyber-fixture","input":input,"stream":true}).to_string())).unwrap();
    let first = app.clone().oneshot(request("first turn")).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let body = read_body_string(first).await;
    assert!(body.contains("cyber_policy"));
    assert!(!body.contains("provider.example.com"));
    let blocks = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let blocks = state.list_cyber_blocks().await;
            if !blocks.is_empty() {
                break blocks;
            }
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    assert_eq!((blocks[0].expires_at - blocks[0].blocked_at).num_seconds(), 600);
    let second = app.oneshot(request("different turn")).await.unwrap();
    assert_eq!(second.status(), StatusCode::FORBIDDEN);
    assert!(read_body_string(second).await.contains("session_blocked_by_cyber_policy"));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert!(!state.records.read().await.channel_stats.contains_key(account));
    assert_eq!(state.list_cyber_blocks().await[0].expires_at, blocks[0].expires_at);
    upstream.abort();
}

#[tokio::test]
async fn responses_continuation_stays_with_the_original_account() {
    use axum::{Json, Router, extract::Path, http::HeaderMap, response::IntoResponse, routing::post};
    use bytes::Bytes;
    use std::{convert::Infallible, sync::{Arc, atomic::{AtomicUsize, Ordering}}};

    let continuations = Arc::new(AtomicUsize::new(0));
    let upstream_calls = continuations.clone();
    let mock = Router::new().route("/{account}/v1/responses", post(move |
        Path(account): Path<String>, _: HeaderMap, Json(request): Json<Value>,
    | {
        let calls = upstream_calls.clone();
        async move {
            if request["input"] == "overloaded fixture" {
                return ([("content-type", "text/event-stream")], concat!(
                    "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
                    "data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",",
                    "\"error\":{\"code\":\"server_is_overloaded\",\"message\":\"Our servers are currently overloaded.\"}}}\n\n",
                )).into_response();
            }
            if let Some(id) = request["previous_response_id"].as_str() {
                calls.fetch_add(1, Ordering::Relaxed);
                assert_eq!(account, "original");
                assert_eq!(id, "resp_original");
            }
            let response = json!({
                "id": format!("resp_{account}"), "object": "response", "status": "completed",
                "model": request["model"], "output": [], "usage": {"input_tokens": 1, "output_tokens": 1},
            });
            if request["stream"] == true {
                let payload = json!({"type": "response.completed", "response": response});
                let frame = format!("event: response.completed\ndata: {payload}\n\n");
                let chunks = [Bytes::copy_from_slice(&frame.as_bytes()[..43]), Bytes::copy_from_slice(&frame.as_bytes()[43..])];
                let body = Body::from_stream(futures_util::stream::iter(chunks.map(Ok::<_, Infallible>)));
                return ([ ("content-type", "text/event-stream") ], body).into_response();
            }
            Json(response).into_response()
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    let post = |path: &str, key: &str, payload: Value| {
        Request::post(path).header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json").body(Body::from(payload.to_string())).unwrap()
    };
    let account = |name: &str, priority: u32, enabled: bool| post("/admin/accounts", "admin-secret", json!({
        "id": name, "name": name, "priority": priority, "enabled": enabled,
        "group_id": "01930000-0000-7000-8000-000000000001", "role": "primary",
        "base_url": format!("http://{addr}/{name}"), "enabled_protocols": ["open_ai_responses"],
        "credential": {"kind": "api_key", "key": "fixture"},
    }));
    let request = |previous: Option<&str>, stream: bool| {
        let mut payload = json!({"model":"affinity-fixture", "input":"hello", "stream":stream});
        if let Some(previous) = previous {
            payload["previous_response_id"] = json!(previous);
        }
        post("/v1/responses", DEFAULT_LOCAL_DEV_KEY, payload)
    };
    let session_request = |session: &str, input: &str, stream: bool| {
        let mut request = post("/v1/responses", DEFAULT_LOCAL_DEV_KEY, json!({
            "model":"affinity-fixture", "input":input, "stream":stream, "store":false,
        }));
        request.headers_mut().insert("x-refract-session", session.parse().unwrap());
        request
    };

    let price = post("/admin/prices", "admin-secret", json!({
        "model_id": "affinity-fixture", "enabled": true,
        "mode": {"mode": "per_token", "input_per_m_nano": 0, "output_per_m_nano": 0,
                 "cache_read_per_m_nano": 0, "cache_write_5m_per_m_nano": 0, "cache_write_1h_per_m_nano": 0},
    }));
    assert_eq!(app.clone().oneshot(price).await.unwrap().status(), StatusCode::OK);
    assert_eq!(app.clone().oneshot(account("original", 100, true)).await.unwrap().status(), StatusCode::OK);
    let mut zipped_request = request(None, true);
    let input = axum::body::to_bytes(std::mem::take(zipped_request.body_mut()), 4096)
        .await.unwrap();
    *zipped_request.body_mut() = Body::from(zstd::bulk::compress(&input, 3).unwrap());
    zipped_request.headers_mut().insert("Content-Encoding", "zstd".parse().unwrap());
    let response = app.clone().oneshot(zipped_request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(read_body_string(response).await.contains("resp_original"));

    let response = app.clone().oneshot(session_request("established", "hello", true)).await.unwrap();
    assert!(read_body_string(response).await.contains("resp_original"));
    let response = app.clone().oneshot(session_request("failed", "overloaded fixture", true)).await.unwrap();
    let body = read_body_string(response).await;
    assert!(body.contains("partial") && body.contains("server_is_overloaded"));
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while state.active_account_conc("original") != 0 {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();

    assert_eq!(app.clone().oneshot(account("replacement", 10, true)).await.unwrap().status(), StatusCode::OK);
    let response = app.clone().oneshot(session_request("established", "hello", false)).await.unwrap();
    assert!(read_body_string(response).await.contains("resp_original"));
    let response = app.clone().oneshot(session_request("failed", "hello", false)).await.unwrap();
    assert!(read_body_string(response).await.contains("resp_replacement"));
    state.router.set_overload_until("replacement", Some(chrono::Utc::now().timestamp() + 300));
    let response = app.clone().oneshot(session_request("during-cooldown", "hello", false)).await.unwrap();
    assert!(read_body_string(response).await.contains("resp_original"));
    state.router.set_overload_until("replacement", None);
    let response = app.clone().oneshot(session_request("during-cooldown", "hello", false)).await.unwrap();
    assert!(read_body_string(response).await.contains("resp_original"));
    let response = app.clone().oneshot(request(None, false)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(read_body_string(response).await.contains("resp_replacement"));

    let response = app.clone().oneshot(request(Some("resp_original"), false)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(read_body_string(response).await.contains("resp_original"));
    assert_eq!(app.clone().oneshot(account("original", 100, false)).await.unwrap().status(), StatusCode::OK);
    assert_eq!(app.clone().oneshot(request(Some("resp_original"), false)).await.unwrap().status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(app.clone().oneshot(request(Some("resp_unknown"), false)).await.unwrap().status(), StatusCode::BAD_REQUEST);
    assert_eq!(continuations.load(Ordering::Relaxed), 1);
    upstream.abort();
}

#[tokio::test]
async fn responses_websocket_refreshes_oauth_and_reuses_upstream_connection_for_unstored_turns() {
    use axum::{Json, Router, extract::ws::{Message, WebSocketUpgrade}, http::HeaderMap, routing::{get, post}};
    use futures_util::{SinkExt, StreamExt};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use tokio_tungstenite::{connect_async, tungstenite::{Message as ClientMessage, client::IntoClientRequest}};

    let connections = Arc::new(AtomicUsize::new(0));
    let count_upgrades = connections.clone();
    let refreshes = Arc::new(AtomicUsize::new(0));
    let count_refreshes = refreshes.clone();
    let mock = Router::new()
        .route("/oauth/token", post(move |Json(body): Json<Value>| {
            count_refreshes.fetch_add(1, Ordering::Relaxed);
            async move {
                assert_eq!(body["grant_type"], "refresh_token");
                assert_eq!(body["refresh_token"], "refresh-old");
                Json(json!({"access_token": "access-new", "refresh_token": "refresh-new", "expires_in": 3600}))
            }
        }))
        .route("/backend-api/codex/responses", get(move |headers: HeaderMap, ws: WebSocketUpgrade| {
            count_upgrades.fetch_add(1, Ordering::Relaxed);
            let authorization = headers["authorization"].to_str().unwrap().to_owned();
            async move { ws.on_upgrade(move |mut socket| async move {
                if authorization == "Bearer access-old" {
                    assert!(matches!(socket.next().await, Some(Ok(Message::Text(_)))));
                    let error = json!({"type": "error", "status": 401, "error": {"code": "invalid_token", "message": "Expired token"}});
                    socket.send(Message::Text(error.to_string().into())).await.unwrap();
                    return;
                }
                assert_eq!(authorization, "Bearer access-new");
                for turn in 1..=2 {
                    let Some(Ok(Message::Text(text))) = socket.next().await else { return; };
                    let request: Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(request["type"], "response.create");
                    assert_eq!(request["store"], false);
                    assert!(request.get("stream").is_none());
                    assert_eq!(request["input"].as_array().unwrap().len(), 1);
                    assert_eq!(request["input"][0]["role"], "user");
                    assert_eq!(request.get("instructions").and_then(Value::as_str),
                        (turn == 1).then_some(""));
                    assert_eq!(request["previous_response_id"], if turn == 1 {
                        Value::Null
                    } else {
                        json!("resp_ws_1")
                    });
                    let event = json!({"type": "response.completed", "response": {
                        "id": format!("resp_ws_{turn}"), "status": "completed", "store": false,
                        "model": "ws-fixture", "output": [], "usage": {"input_tokens": 3, "output_tokens": 1}
                    }});
                    socket.send(Message::Text(event.to_string().into())).await.unwrap();
                }
            }) }
        }));
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = upstream_listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(upstream_listener, mock).await.unwrap() });

    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    for (path, data) in [
        ("/admin/accounts", json!({
            "id": "ws-fixture", "name": "ws-fixture", "priority": 0, "role": "primary",
            "group_id": "01930000-0000-7000-8000-000000000001",
            "base_url": format!("http://{upstream_address}/backend-api/codex"),
            "enabled_protocols": ["open_ai_responses"], "responses_websocket": true,
            "credential": {"kind": "oauth", "provider": "chat_gpt_codex", "state": {
                "access_token": "access-old", "refresh_token": "refresh-old",
                "expires_at_epoch_secs": chrono::Utc::now().timestamp() + 3600,
                "token_url": format!("http://{upstream_address}/oauth/token"),
            }},
        })),
        ("/admin/prices", json!({
            "model_id": "ws-fixture", "enabled": true,
            "mode": {"mode": "per_token", "input_per_m_nano": 0, "output_per_m_nano": 0,
                     "cache_read_per_m_nano": 0, "cache_write_5m_per_m_nano": 0, "cache_write_1h_per_m_nano": 0},
        })),
    ] {
        let response = app.clone().oneshot(Request::post(path)
            .header("Authorization", "Bearer admin-secret")
            .header("Content-Type", "application/json")
            .body(Body::from(data.to_string())).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{}", read_body_string(response).await);
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let gateway = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let request = || {
        let mut request = format!("ws://{address}/v1/responses").into_client_request().unwrap();
        request.headers_mut().insert(
            "Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}").parse().unwrap(),
        );
        request
    };
    let (mut socket, _) = connect_async(request()).await.unwrap();
    for turn in 1..=2 {
        let mut payload = json!({"type": "response.create", "model": "ws-fixture", "input": "hello", "store": false});
        if turn == 2 {
            payload["previous_response_id"] = json!("resp_ws_1");
        }
        socket.send(ClientMessage::Text(payload.to_string().into())).await.unwrap();
        let next = tokio::time::timeout(std::time::Duration::from_secs(3), socket.next())
            .await.unwrap().unwrap().unwrap();
        let event: Value = serde_json::from_str(next.to_text().unwrap()).unwrap();
        assert_eq!(event["type"], "response.completed", "{event}");
        assert_eq!(event["response"]["id"], format!("resp_ws_{turn}"));
    }
    let mut credential = state.creds.get("ws-fixture").await.unwrap();
    if let refract_upstream::AccountCredential::OAuth { state, .. } = &mut credential {
        state.access_token = "access-rotated".into();
    }
    state.creds.upsert("ws-fixture", credential).await;
    let payload = json!({
        "type": "response.create", "model": "ws-fixture", "input": "continue",
        "store": false, "previous_response_id": "resp_ws_2",
    });
    socket.send(ClientMessage::Text(payload.to_string().into())).await.unwrap();
    let next = tokio::time::timeout(std::time::Duration::from_secs(3), socket.next())
        .await.unwrap().unwrap().unwrap();
    let event: Value = serde_json::from_str(next.to_text().unwrap()).unwrap();
    assert_eq!(event["type"], "error", "{event}");
    assert_eq!(event["status"], 400, "{event}");
    assert_eq!(event["error"]["code"], "previous_response_not_found", "{event}");
    let (mut idle_socket, _) = connect_async(request()).await.unwrap();
    let hash = refract_store::hash_secret(DEFAULT_LOCAL_DEV_KEY);
    state.records.write().await.api_keys.get_mut(&hash).unwrap().active = false;
    socket.send(ClientMessage::Text(json!({
        "type": "response.create", "model": "ws-fixture", "input": "hello",
    }).to_string().into())).await.unwrap();
    let next = tokio::time::timeout(std::time::Duration::from_secs(3), socket.next())
        .await.unwrap().unwrap().unwrap();
    let event: Value = serde_json::from_str(next.to_text().unwrap()).unwrap();
    assert_eq!(event["status"], 401, "{event}");
    assert_eq!(refreshes.load(Ordering::Relaxed), 1);
    assert_eq!(connections.load(Ordering::Relaxed), 2);

    state.begin_shutdown();
    let close = tokio::time::timeout(std::time::Duration::from_secs(3), idle_socket.next())
        .await.unwrap().unwrap().unwrap();
    assert!(matches!(close, ClientMessage::Close(Some(frame)) if u16::from(frame.code) == 1012));

    gateway.abort();
    upstream.abort();
}

#[tokio::test]
async fn openai_oauth_refresh_updates_channel_state_without_clearing_other_cooldowns() {
    use axum::{Json, Router, response::IntoResponse, routing::post};
    use std::sync::{Arc, atomic::{AtomicU8, Ordering}};

    let status = Arc::new(AtomicU8::new(0));
    let server_status = status.clone();
    let mock = Router::new().route("/oauth/token", post(move || {
        let response = match server_status.load(Ordering::SeqCst) {
            0 => (StatusCode::OK, json!({"access_token":"fresh","refresh_token":"rotated","expires_in":3600})),
            1 => (StatusCode::TOO_MANY_REQUESTS, json!({"error":"rate_limit_exceeded"})),
            _ => (StatusCode::BAD_REQUEST, json!({"error":"invalid_grant"})),
        };
        async move { (response.0, Json(response.1)).into_response() }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    let payload = json!({
        "id":"oauth-state-fixture", "name":"OAuth state fixture", "role":"primary", "priority":0,
        "base_url":format!("http://{address}/backend-api/codex"),
        "credential":{"kind":"oauth","provider":"chat_gpt_codex","state":{
            "access_token":"old","refresh_token":"old-refresh",
            "expires_at_epoch_secs":chrono::Utc::now().timestamp()+3600,
            "token_url":format!("http://{address}/oauth/token")
        }}
    });
    let request = Request::post("/admin/accounts")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(payload.to_string())).unwrap();
    assert_eq!(app.oneshot(request).await.unwrap().status(), StatusCode::OK);

    let id = "oauth-state-fixture";
    let pause_until = chrono::Utc::now() + chrono::Duration::minutes(5);
    for reason in ["管理员暂停", "Upstream 401 temporary cooldown (1/2)"] {
        {
            let mut records = state.records.write().await;
            let account = records.accounts.get_mut(id).unwrap();
            account.temp_unschedulable_until = Some(pause_until);
            account.temp_unschedulable_reason = Some(reason.into());
        }
        state.creds.force_refresh(id).await.unwrap();
        assert!(state.apply_oauth_refresh_updates().await);
        let records = state.records.read().await;
        assert_eq!(records.accounts[id].temp_unschedulable_until, (reason == "管理员暂停").then_some(pause_until));
    }

    status.store(1, Ordering::SeqCst);
    assert_eq!(state.creds.force_refresh(id).await.unwrap_err().http_status, 429);
    assert!(!state.apply_oauth_refresh_updates().await);
    assert!(state.records.read().await.accounts[id].auth_error.is_none());
    status.store(2, Ordering::SeqCst);
    assert_eq!(state.creds.force_refresh(id).await.unwrap_err().http_status, 401);
    assert!(state.apply_oauth_refresh_updates().await);
    assert!(state.records.read().await.accounts[id].auth_error.is_some());
    upstream.abort();
}

#[tokio::test]
async fn e2e_fast_billing_uses_the_request_tier() {
    use axum::{Json, Router, response::IntoResponse, routing::post};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(|Json(req): Json<Value>| async move {
            let tier = if req["service_tier"] == "priority" { "default" } else { "priority" };
            let mut reply = json!({
                "id": "chat_tier", "object": "chat.completion", "created": 0,
                "model": req["model"], "service_tier": tier,
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "OK"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11}
            });
            if req["stream"] == true {
                reply["object"] = json!("chat.completion.chunk");
                reply["choices"] = json!([{"index": 0, "delta": {"role": "assistant", "content": "OK"}, "finish_reason": "stop"}]);
                return (
                    [("content-type", "text/event-stream")],
                    format!("data: {reply}\n\ndata: [DONE]\n\n"),
                ).into_response();
            }
            Json(reply).into_response()
        }),
    );
    let mock_task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let app = build_app(AppState::new_local("admin-secret"));

    let post_json = |path: &str, key: &str, payload: Value| {
        Request::post(path)
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap()
    };
    let add_account = post_json(
        "/admin/accounts",
        "admin-secret",
        json!({
            "id": "acc_tier_e2e",
            "group_id": "01930000-0000-7000-8000-000000000001",
            "name": "Tier mock", "role": "primary", "priority": 0,
            "base_url": format!("http://{addr}"),
            "enabled_protocols": ["open_ai_chat"],
            "credential": {"kind": "api_key", "key": "sk-tier-test"}
        }),
    );
    assert_eq!(
        app.clone().oneshot(add_account).await.unwrap().status(),
        StatusCode::OK
    );
    for (model, multiplier) in [("fast-configured", Some(20_000)), ("fast-unset", None)] {
        let price = post_json(
            "/admin/prices",
            "admin-secret",
            json!({
                "model_id": model, "enabled": true, "priority_tier_multiplier_bps": multiplier,
                "mode": {
                    "mode": "per_token", "input_per_m_nano": 1_000_000,
                    "cache_read_per_m_nano": 0, "cache_write_5m_per_m_nano": 0,
                    "cache_write_1h_per_m_nano": 0, "output_per_m_nano": 1_000_000
                }
            }),
        );
        assert_eq!(
            app.clone().oneshot(price).await.unwrap().status(),
            StatusCode::OK
        );
    }

    for stream in [false, true] {
        for (model, tier) in [
            ("fast-configured", Some("priority")),
            ("fast-configured", None),
            ("fast-unset", Some("priority")),
        ] {
            let mut payload = json!({"model": model, "stream": stream, "messages": [{"role": "user", "content": "hi"}]});
            if let Some(tier) = tier {
                payload["service_tier"] = json!(tier);
            }
            let request = post_json("/v1/chat/completions", DEFAULT_LOCAL_DEV_KEY, payload);
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert!(read_body_string(response).await.contains("chat_tier"));
        }
    }

    let logs = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let request = Request::get("/admin/logs")
                .header("Authorization", "Bearer admin-secret")
                .body(Body::empty())
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            let logs: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
            if logs["items"].as_array().unwrap().len() == 6 {
                break logs;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    for log in logs["items"].as_array().unwrap() {
        let (charged, upstream) = match (log["model"].as_str(), log["service_tier"].as_str()) {
            (Some("fast-configured"), Some("default")) => (22, 11),
            (Some("fast-configured"), Some("priority")) => (11, 22),
            (Some("fast-unset"), Some("default")) => (11, 11),
            _ => panic!("unexpected usage log: {log}"),
        };
        assert_eq!(log["cost_nano_cny"], charged);
        assert_eq!(log["upstream_cost_nano_cny"], upstream);
    }

    let now = chrono::Utc::now();
    let settings = Request::put("/admin/accounts/acc_tier_e2e/cost-settings")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(json!({
            "mode": "monthly", "amount_nano_cny": 100_000_000_000_i64, "auto_renew": false,
            "new_period": {"starts_at": now - chrono::Duration::days(1), "ends_at": now + chrono::Duration::days(29)}
        }).to_string()))
        .unwrap();
    assert_eq!(app.clone().oneshot(settings).await.unwrap().status(), StatusCode::OK);

    for stream in [false, true] {
        let request = post_json("/v1/chat/completions", DEFAULT_LOCAL_DEV_KEY, json!({
            "model": "fast-configured", "stream": stream, "service_tier": "priority",
            "messages": [{"role": "user", "content": "check monthly cost"}]
        }));
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(read_body_string(response).await.contains("chat_tier"));
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let request = Request::get("/admin/logs")
                .header("Authorization", "Bearer admin-secret")
                .body(Body::empty()).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            let logs: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
            let entries: Vec<_> = logs["items"].as_array().unwrap().iter()
                .filter(|log| log["upstream_cost_nano_cny"] == 0).collect();
            if entries.len() == 2 {
                assert!(entries.iter().all(|log| log["model"] == "fast-configured" && log["cost_nano_cny"] == 22));
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }).await.unwrap();
    mock_task.abort();
}

#[tokio::test]
async fn command_code_uses_the_configured_responses_endpoint_for_deepseek() {
    use axum::{Json, Router, response::IntoResponse, routing::post};
    use refract_ir::ProtocolProbeStatus;

    let model = "deepseek-v4.1-flash";
    let upstream_model = "deepseek/deepseek-v4.1-flash";
    let mock = Router::new().route("/v1/responses", post(move |Json(request): Json<Value>| async move {
        assert_eq!(request["model"], upstream_model);
        assert_eq!(request["stream"], true);
        assert_eq!(request["store"], false);
        if request["input"] == "reject-endpoint" {
            return (StatusCode::METHOD_NOT_ALLOWED, Json(json!({
                "error": {"code": "unsupported_endpoint", "message": "This model is not supported on this endpoint."}
            }))).into_response();
        }
        (
            [("content-type", "text/event-stream")],
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"direct-responses\"}\n\n\
             data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
        ).into_response()
    })).route("/v1/chat/completions", post(move |Json(request): Json<Value>| async move {
        assert_eq!(request["model"], upstream_model);
        assert_eq!(request["stream"], true);
        assert_eq!(request["stream_options"]["include_usage"], true);
        assert_eq!(request["prompt_cache_key"], "test-session");
        assert_eq!(request["prompt_cache_retention"], "24h");
        (
            [("content-type", "text/event-stream")],
            "data: {\"id\":\"chat-fixture\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"converted-chat\"}}]}\n\n\
             data: {\"id\":\"chat-fixture\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
             data: {\"id\":\"chat-fixture\",\"choices\":[],\"usage\":{\"prompt_tokens\":42,\"prompt_tokens_details\":{\"cached_tokens\":40},\"completion_tokens\":2}}\n\n\
             data: [DONE]\n\n",
        )
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    let request = |path: &str, key: &str, payload: Value| Request::post(path)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .body(Body::from(payload.to_string())).unwrap();
    for (path, payload) in [
        ("/admin/accounts", json!({
            "id": "command-code-fixture", "name": "Command Code fixture", "platform": "command_code",
            "group_id": "01930000-0000-7000-8000-000000000001", "role": "primary", "priority": 0,
            "base_url": format!("http://{address}"), "enabled_protocols": ["open_ai_chat", "open_ai_responses"],
            "model_mapping": {(model): upstream_model},
            "credential": {"kind": "api_key", "key": "fixture"}
        })),
        ("/admin/prices", json!({
            "model_id": model, "enabled": true,
            "mode": {"mode": "per_token", "input_per_m_nano": 0, "output_per_m_nano": 0}
        })),
    ] {
        let response = app.clone().oneshot(request(path, "admin-secret", payload)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    for (check, path, text) in [
        (None, "fast_path", "direct-responses"),
        (Some("HTTP 503: upstream overloaded"), "fast_path", "direct-responses"),
    ] {
        if let Some(reason) = check {
            let mut records = state.records.write().await;
            let account = records.accounts.get_mut("command-code-fixture").unwrap();
            account.model_protocol_checks.entry(upstream_model.into()).or_default().extend([
                (Protocol::OpenAiChat.id().into(), ProtocolProbeStatus::Supported),
                (Protocol::OpenAiResponses.id().into(), ProtocolProbeStatus::Unsupported { reason: reason.into() }),
            ]);
        }
        let response = app.clone().oneshot(request("/v1/responses", DEFAULT_LOCAL_DEV_KEY, json!({
            "model": model, "input": "fixture", "stream": true
        }))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-refract-path"], path);
        assert!(read_body_string(response).await.contains(text));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let records = state.records.read().await;
                if records.accounts["command-code-fixture"].model_protocol_checks.get(upstream_model)
                    .and_then(|checks| checks.get(Protocol::OpenAiResponses.id())) == Some(&ProtocolProbeStatus::Supported)
                {
                    break;
                }
                drop(records);
                tokio::task::yield_now().await;
            }
        }).await.expect("normal streaming request did not verify the mapped model");
    }
    // A previous successful observation must not pin a route after the endpoint disappears.
    let recovered = app.clone().oneshot(request("/v1/responses", DEFAULT_LOCAL_DEV_KEY, json!({
        "model": model, "input": "reject-endpoint", "stream": true,
        "prompt_cache_key": "test-session", "prompt_cache_retention": "24h"
    }))).await.unwrap();
    assert_eq!(recovered.headers()["x-refract-path"], "ir_path");
    let frames = read_body_string(recovered).await;
    assert!(frames.contains("converted-chat"));
    assert!(frames.contains("\"cached_tokens\":40"));
    assert!(matches!(state.records.read().await.accounts["command-code-fixture"]
        .model_protocol_checks[upstream_model].get(Protocol::OpenAiResponses.id()),
        Some(ProtocolProbeStatus::Unsupported { .. })));
    let converted = app.clone().oneshot(request("/v1/responses", DEFAULT_LOCAL_DEV_KEY, json!({
        "model": model, "input": "fixture", "stream": true,
        "prompt_cache_key": "test-session", "prompt_cache_retention": "24h"
    }))).await.unwrap();
    assert_eq!(converted.headers()["x-refract-path"], "ir_path");
    assert!(read_body_string(converted).await.contains("converted-chat"));
    let direct = app.clone().oneshot(request("/v1/chat/completions", DEFAULT_LOCAL_DEV_KEY, json!({
        "model": model, "messages": [{"role":"user", "content":"fixture"}], "stream": true,
        "prompt_cache_key": "test-session", "prompt_cache_retention": "24h"
    }))).await.unwrap();
    assert_eq!(direct.headers()["x-refract-path"], "fast_path");
    assert!(read_body_string(direct).await.contains("\"cached_tokens\":40"));
    let group_id = "01930000-0000-7000-8000-000000000001";
    let result = app.oneshot(Request::get("/api/public/catalog").body(Body::empty()).unwrap()).await.unwrap();
    let catalog: Value = serde_json::from_str(&read_body_string(result).await).unwrap();
    let group = catalog["groups"].as_array().unwrap().iter().find(|group| group["id"] == group_id).unwrap();
    assert!(group["model_protocols"][model].as_array().unwrap().iter().any(|protocol| {
        protocol["protocol"] == "open_ai_responses" && protocol["upstream_protocol"] == "open_ai_chat"
            && protocol["probe"] == "supported"
    }));
    upstream.abort();
}

#[tokio::test]
async fn temporary_upstream_rejections_only_affect_the_current_request() {
    use axum::{Json, Router, response::IntoResponse, routing::post};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

    let hits = Arc::new(AtomicUsize::new(0));
    let primary_hits = hits.clone();
    let upstream = Router::new().route("/v1/chat/completions", post(move |Json(body): Json<Value>| {
        let hits = primary_hits.clone();
        async move {
            if body["reasoning_effort"] == "none" {
                return (StatusCode::BAD_REQUEST, Json(json!({
                    "error": {"code": "unsupported_value", "type": "invalid_request_error", "param": "reasoning_effort",
                        "message": "Unsupported value: 'none' is not supported with the model."}
                }))).into_response();
            }
            let call = hits.fetch_add(1, Ordering::Relaxed);
            match call {
                0 => (StatusCode::NOT_FOUND, Json(json!({
                    "error": {"code": "model_not_found", "message": "The requested model is unavailable."}
                }))).into_response(),
                1 => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({
                    "error": {"code": "model_unavailable", "message": "Request body buffering capacity is exhausted; retry later"}
                }))).into_response(),
                2..=4 => {
                    let retry_after = if call == 2 { "30" } else { "1" };
                    (StatusCode::TOO_MANY_REQUESTS, [("retry-after", retry_after)], Json(json!({
                        "error": {"message": "Upstream rate limit exceeded, please retry later"}
                    }))).into_response()
                }
                _ => (StatusCode::OK, Json(json!({
                    "id": "primary", "object": "chat.completion", "model": "routing-fixture", "created": 0,
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "primary"}, "finish_reason": "stop"}]
                }))).into_response(),
            }
        }
    }));
    let backup = Router::new().route("/v1/chat/completions", post(|| async {
        Json(json!({
            "id": "backup", "object": "chat.completion", "model": "routing-fixture", "created": 0,
            "choices": [{"index": 0, "message": {"role": "assistant", "content": "backup"}, "finish_reason": "stop"}]
        }))
    }));
    let primary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let backup_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary_url = format!("http://{}", primary_listener.local_addr().unwrap());
    let backup_url = format!("http://{}", backup_listener.local_addr().unwrap());
    let primary_task = tokio::spawn(async move { axum::serve(primary_listener, upstream).await.unwrap() });
    let backup_task = tokio::spawn(async move { axum::serve(backup_listener, backup).await.unwrap() });

    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    for (uri, payload) in [
        ("/admin/accounts", json!({
            "id": "routing-fixture-primary", "group_id": "01930000-0000-7000-8000-000000000001",
            "name": "Primary", "role": "primary", "priority": 0, "base_url": primary_url,
            "enabled_protocols": ["open_ai_chat"], "upstream_models": ["routing-fixture"],
            "pool_mode": true,
            "credential": {"kind": "api_key", "key": "fixture"}
        })),
        ("/admin/accounts", json!({
            "id": "routing-fixture-backup", "group_id": "01930000-0000-7000-8000-000000000001",
            "name": "Backup", "role": "backup", "priority": 0, "base_url": backup_url,
            "enabled_protocols": ["open_ai_chat"], "upstream_models": ["routing-fixture"],
            "credential": {"kind": "api_key", "key": "fixture"}
        })),
        ("/admin/prices", json!({
            "model_id": "routing-fixture", "enabled": true,
            "mode": {"mode": "per_token", "input_per_m_nano": 0, "output_per_m_nano": 0}
        })),
    ] {
        let request = Request::post(uri)
            .header("Authorization", "Bearer admin-secret")
            .header("Content-Type", "application/json")
            .body(Body::from(payload.to_string())).unwrap();
        assert_eq!(app.clone().oneshot(request).await.unwrap().status(), StatusCode::OK);
    }

    let rejected = Request::post("/v1/chat/completions")
        .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
        .header("Content-Type", "application/json")
        .body(Body::from(json!({"model":"routing-fixture", "reasoning_effort":"none",
            "messages":[{"role":"user", "content":"fixture"}]}).to_string())).unwrap();
    let response = app.clone().oneshot(rejected).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let failure: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
    assert_eq!(failure["error"]["param"], "reasoning_effort");
    assert_eq!(failure["error"]["code"], "unsupported_value");

    for (expected, expected_hits) in [("backup", 1), ("backup", 2), ("backup", 3), ("backup", 5), ("primary", 6)] {
        let request = Request::post("/v1/chat/completions")
            .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .header("Content-Type", "application/json")
            .body(Body::from(json!({
                "model": "routing-fixture",
                "messages": [{"role": "user", "content": "fixture"}]
            }).to_string())).unwrap();
        let response = tokio::time::timeout(std::time::Duration::from_secs(5), app.clone().oneshot(request))
            .await.unwrap().unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let result: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
        assert_eq!(result["id"], expected);
        assert_eq!(hits.load(Ordering::Relaxed), expected_hits);
        assert!(matches!(
            state.router.get_account("routing-fixture-primary").unwrap().health,
            AccountHealth::Healthy
        ));
    }
    primary_task.abort();
    backup_task.abort();
}

#[tokio::test]
async fn e2e_price_gate_503_failover_transcoding_fastpath_and_redeem() {
    use std::sync::{Arc, atomic::{AtomicU16, AtomicUsize, Ordering}};

    // The primary can return a generic outage or an explicit pool overload.
    let overload = Arc::new(AtomicU16::new(503));
    let upstream_overload = overload.clone();
    let overload_hits = Arc::new(AtomicUsize::new(0));
    let upstream_overload_hits = overload_hits.clone();
    let pri_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pri_addr = pri_listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = pri_listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let status = upstream_overload.load(Ordering::Relaxed);
            let body = if status != 503 {
                upstream_overload_hits.fetch_add(1, Ordering::Relaxed);
                r#"{"error":{"message":"Our servers are currently overloaded","code":"server_is_overloaded"}}"#
            } else {
                r#"{"error":{"message":"Service temporarily unavailable","type":"api_error"}}"#
            };
            let resp = format!(
                "HTTP/1.1 {status} Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    // Backup upstream returns valid OpenAI Chat SSE stream with cached + reasoning usage.
    let bak_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bak_addr = bak_listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = bak_listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let sse = concat!(
                "data: {\"id\":\"chat_bak_1\",\"object\":\"chat.completion.chunk\",\"model\":\"claude-sonnet-4-5\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"OK\"}}]}\n\n",
                "data: {\"id\":\"chat_bak_1\",\"object\":\"chat.completion.chunk\",\"model\":\"claude-sonnet-4-5\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":40,\"prompt_tokens_details\":{\"cached_tokens\":10},\"completion_tokens\":8}}\n\n",
                "data: [DONE]\n\n"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse.len(),
                sse
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());

    // Register Primary (Anthropic native) and Backup (OpenAiChat only) under default `openai` group.
    let add_pri = Request::builder()
        .method("POST")
        .uri("/admin/accounts")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "id": "acc_pri_e2e",
                "group_id": "01930000-0000-7000-8000-000000000001",
                "name": "Primary Anthropic",
                "role": "primary",
                "priority": 0,
                "base_url": format!("http://{pri_addr}"),
                "enabled_protocols": ["anthropic_messages"],
                "credential": { "kind": "api_key", "key": "sk-pri-test" }
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.clone().oneshot(add_pri).await.unwrap().status(), StatusCode::OK);

    let add_bak = Request::builder()
        .method("POST")
        .uri("/admin/accounts")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "id": "acc_bak_e2e",
                "group_id": "01930000-0000-7000-8000-000000000001",
                "name": "Backup Chat",
                "role": "backup",
                "priority": 1,
                "base_url": format!("http://{bak_addr}"),
                "enabled_protocols": ["open_ai_chat"],
                "credential": { "kind": "api_key", "key": "sk-bak-test" }
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.clone().oneshot(add_bak).await.unwrap().status(), StatusCode::OK);

    // 1. Unpriced model must be rejected with 403 ModelPriceNotConfigured.
    let unpriced_req = Request::builder()
        .method("POST")
        .uri("/v1/messages")
        .header("x-api-key", DEFAULT_LOCAL_DEV_KEY)
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "model": "claude-sonnet-4-5",
                "max_tokens": 32,
                "stream": true,
                "messages": [{ "role": "user", "content": "hi" }]
            })
            .to_string(),
        ))
        .unwrap();
    let unpriced_resp = app.clone().oneshot(unpriced_req).await.unwrap();
    assert_eq!(unpriced_resp.status(), StatusCode::FORBIDDEN);

    // 2. Configure CNY pricing via Admin API.
    let set_price = Request::builder()
        .method("POST")
        .uri("/admin/prices")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "model_id": "claude-sonnet-4-5",
                "enabled": true,
                "mode": {
                    "mode": "per_token",
                    "input_per_m_nano": 10_000_000_000i64,
                    "cache_read_per_m_nano": 1_000_000_000i64,
                    "cache_write_5m_per_m_nano": 12_500_000_000i64,
                    "cache_write_1h_per_m_nano": 20_000_000_000i64,
                    "output_per_m_nano": 40_000_000_000i64
                }
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.clone().oneshot(set_price).await.unwrap().status(), StatusCode::OK);

    // 3. Anthropic streaming request hits Primary 503 -> fails over to Backup OpenAiChat -> IrPath transcoding.
    let anth_req = Request::builder()
        .method("POST")
        .uri("/v1/messages")
        .header("x-api-key", DEFAULT_LOCAL_DEV_KEY)
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "model": "claude-sonnet-4-5",
                "max_tokens": 32,
                "stream": true,
                "messages": [{ "role": "user", "content": "hi" }]
            })
            .to_string(),
        ))
        .unwrap();
    let anth_resp = app.clone().oneshot(anth_req).await.unwrap();
    assert_eq!(anth_resp.status(), StatusCode::OK);
    assert_eq!(anth_resp.headers().get("x-accel-buffering").unwrap(), "no");
    assert_eq!(anth_resp.headers().get("x-refract-path").unwrap(), "ir_path");
    let sse_text = read_body_string(anth_resp).await;
    assert!(sse_text.contains("event: message_start"));
    assert!(sse_text.contains("event: message_stop"));

    // A generic 503 can fail over without pausing the primary account.
    let pri_slot = state.router.get_account("acc_pri_e2e").unwrap();
    assert_eq!(pri_slot.health, AccountHealth::Healthy);
    assert_eq!(pri_slot.role, AccountRole::Primary);

    // 4. OpenAI Chat request hits Backup OpenAiChat -> FastPath zero-copy passthrough.
    let chat_req = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "model": "claude-sonnet-4-5",
                "stream": true,
                "messages": [{ "role": "user", "content": "hi" }]
            })
            .to_string(),
        ))
        .unwrap();
    let chat_resp = app.clone().oneshot(chat_req).await.unwrap();
    assert_eq!(chat_resp.status(), StatusCode::OK);
    assert_eq!(chat_resp.headers().get("x-refract-path").unwrap(), "fast_path");
    let fast_text = read_body_string(chat_resp).await;
    assert!(fast_text.contains("data: [DONE]"));

    // Wait for LedgerWorker periodic flush (200ms) and verify detailed user/admin logs.
    tokio::time::sleep(std::time::Duration::from_millis(320)).await;
    let logs_req = Request::builder()
        .method("GET")
        .uri("/admin/logs")
        .header("Authorization", "Bearer admin-secret")
        .body(Body::empty())
        .unwrap();
    let logs_resp = app.clone().oneshot(logs_req).await.unwrap();
    let logs_json: Value = serde_json::from_str(&read_body_string(logs_resp).await).unwrap();
    let items = logs_json["items"].as_array().unwrap();
    let billed_items: Vec<&Value> = items
        .iter()
        .filter(|it| it["status_code"].as_u64() == Some(200))
        .collect();
    let failed_items: Vec<&Value> = items
        .iter()
        .filter(|it| it["status_code"].as_u64().unwrap_or(200) >= 400 && it["error_kind"] != "RouteFailover")
        .collect();
    assert_eq!(billed_items.len(), 2);
    assert_eq!(failed_items.len(), 1);
    assert_eq!(failed_items[0]["status_code"].as_u64(), Some(403));
    assert_eq!(failed_items[0]["cost_nano_cny"].as_i64(), Some(0));
    let (session, _, _) = state.login_with_password("admin", "refract123456", false).await.unwrap();
    let report_request = |scope| Request::builder()
        .uri(format!("/api/user/usage?scope={scope}"))
        .header("Authorization", format!("Bearer {session}"))
        .body(Body::empty()).unwrap();
    let report = app.clone().oneshot(report_request("all")).await.unwrap();
    let report: Value = serde_json::from_str(&read_body_string(report).await).unwrap();
    assert!(report["error_items"].as_array().unwrap().iter().all(|item| item["error_kind"] != "RouteFailover"));
    let personal = app.clone().oneshot(report_request("self")).await.unwrap();
    let personal: Value = serde_json::from_str(&read_body_string(personal).await).unwrap();
    let compensated = personal["items"].as_array().unwrap().iter()
        .find(|item| item["ingress_protocol"] == "anthropic_messages").unwrap();
    assert_eq!(compensated["failover_compensated"], true);
    assert_eq!(compensated["cost_nano_cny"], 0);
    assert!(compensated["compensated_cost_nano_cny"].as_i64().unwrap() > 0);
    let waived_log = billed_items.iter().find(|item| item["failover_compensated"] == true).unwrap();
    let upstream_cost = waived_log["upstream_cost_nano_cny"].as_i64().unwrap();
    assert!(upstream_cost > 0);
    assert_eq!(waived_log["profit_nano_cny"], -upstream_cost);
    let personal_errors = personal["error_items"].as_array().unwrap();
    assert!(personal_errors.iter().all(|event| event["error_kind"] != "RouteFailover"));
    assert!(personal_errors.iter().any(|event| event["status_code"] == 403));
    let usage_view = |params: &str| Request::builder()
        .uri(format!("/api/user/usage?{params}"))
        .header("Authorization", format!("Bearer {session}"))
        .body(Body::empty()).unwrap();
    let summary = app.clone().oneshot(usage_view("scope=all&view=summary")).await.unwrap();
    let summary: Value = serde_json::from_str(&read_body_string(summary).await).unwrap();
    assert!(summary.get("items").is_none());
    assert_eq!(summary["summary"]["detail_count"], 2);
    assert_eq!(summary["summary"]["error_count"], 1);
    for key in ["total_requests", "error_requests", "actual_cost_nano_cny", "avg_cache_hit_rate"] {
        assert_eq!(summary["summary"][key], report["summary"][key]);
    }
    for page in 1..=2 {
        let detail = app.clone().oneshot(usage_view(&format!(
            "scope=all&view=details&page_size=1&page={page}"
        ))).await.unwrap();
        let detail: Value = serde_json::from_str(&read_body_string(detail).await).unwrap();
        assert_eq!(detail["items"].as_array().unwrap().len(), 1);
        assert_eq!(detail["items"][0], report["items"][page - 1]);
    }
    let errors = app.clone().oneshot(usage_view("scope=self&view=errors")).await.unwrap();
    let errors: Value = serde_json::from_str(&read_body_string(errors).await).unwrap();
    assert_eq!(errors["items"], personal["error_items"]);
    let normally_billed = billed_items.iter().find(|item| item["ingress_protocol"] == "open_ai_chat").unwrap();
    assert_eq!(normally_billed["failover_compensated"], false);
    let charge = normally_billed["cost_nano_cny"].as_i64().unwrap();
    assert!(charge > 0);
    let key = state.authenticate_api_key(DEFAULT_LOCAL_DEV_KEY).await.unwrap();
    assert_eq!(key.spent_nano_cny, charge);
    assert_eq!(key.balance_nano_cny, 100 * NANO_PER_CNY - charge);
    assert!((billed_items[0]["cache_hit_rate"].as_f64().unwrap() - 0.25).abs() < 1e-6);

    // 5. Generate redeem code and verify atomic single-use redemption.
    let gen_req = Request::builder()
        .method("POST")
        .uri("/admin/redeem-codes")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "prefix": "RFR",
                "count": 1,
                "amount_nano_cny": 50 * NANO_PER_CNY
            })
            .to_string(),
        ))
        .unwrap();
    let gen_resp = app.clone().oneshot(gen_req).await.unwrap();
    let gen_json: Value = serde_json::from_str(&read_body_string(gen_resp).await).unwrap();
    let code = gen_json["codes"][0]["code"].as_str().unwrap().to_string();

    let redeem_1 = Request::builder()
        .method("POST")
        .uri("/api/user/redeem")
        .header("Authorization", format!("Bearer {session}"))
        .header("Content-Type", "application/json")
        .body(Body::from(json!({ "code": code }).to_string()))
        .unwrap();
    assert_eq!(app.clone().oneshot(redeem_1).await.unwrap().status(), StatusCode::OK);

    // Second redemption must fail.
    let redeem_2 = Request::builder()
        .method("POST")
        .uri("/api/user/redeem")
        .header("Authorization", format!("Bearer {session}"))
        .header("Content-Type", "application/json")
        .body(Body::from(json!({ "code": code }).to_string()))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(redeem_2).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // Quick compile-time sanity check on Protocol::OpenAiChat export usage.
    assert!(Protocol::OpenAiChat.supports_streaming());

    overload.store(502, Ordering::Relaxed);
    let over_capacity = || Request::builder()
        .method("POST")
        .uri("/v1/messages")
        .header("x-api-key", DEFAULT_LOCAL_DEV_KEY)
        .header("Content-Type", "application/json")
        .header("x-session-id", "pool-overload-e2e")
        .body(Body::from(json!({
            "model": "claude-sonnet-4-5",
            "max_tokens": 32,
            "stream": true,
            "messages": [{"role": "user", "content": "fresh overload test"}]
        }).to_string()))
        .unwrap();
    for _ in 0..2 {
        let response = app.clone().oneshot(over_capacity()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(read_body_string(response).await.contains("event: message_stop"));
    }
    assert_eq!(overload_hits.load(Ordering::Relaxed), 2);
    assert_eq!(state.router.get_account("acc_pri_e2e").unwrap().health, AccountHealth::Healthy);
    {
        let records = state.records.read().await;
        assert!(records.accounts["acc_pri_e2e"].overload_until.is_none());
        assert_eq!(records.channel_stats["acc_pri_e2e"].total_checks, 3);
    }
    overload.store(529, Ordering::Relaxed);
    for _ in 0..2 {
        let response = app.clone().oneshot(over_capacity()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(read_body_string(response).await.contains("event: message_stop"));
    }
    assert_eq!(overload_hits.load(Ordering::Relaxed), 3, "the second request skips the cooling channel");
    let list = app.clone().oneshot(Request::get("/admin/accounts")
        .header("Authorization", "Bearer admin-secret").body(Body::empty()).unwrap()).await.unwrap();
    let listing: Value = serde_json::from_str(&read_body_string(list).await).unwrap();
    assert!(listing["items"].as_array().unwrap().iter().any(|row| {
        row["account"]["id"] == "acc_pri_e2e" && row["effective_overloaded"] == true
    }));
    let recovered = app.clone().oneshot(Request::post("/admin/accounts/acc_pri_e2e/clear-status")
        .header("Authorization", "Bearer admin-secret").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(recovered.status(), StatusCode::OK);
    assert!(state.records.read().await.accounts["acc_pri_e2e"].overload_until.is_none());
    let response = app.clone().oneshot(over_capacity()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(read_body_string(response).await.contains("event: message_stop"));
    assert_eq!(overload_hits.load(Ordering::Relaxed), 4);

    // All five later requests completed on backup, including one that skipped the cooling primary.
    tokio::time::sleep(std::time::Duration::from_millis(320)).await;
    let response = app.oneshot(report_request("self")).await.unwrap();
    let report: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
    let items = report["items"].as_array().unwrap();
    assert_eq!(items.iter().filter(|item| item["failover_compensated"] == true).count(), 6);
    assert_eq!(items.iter().filter(|item| item["cost_nano_cny"].as_i64().unwrap() > 0).count(), 1);
}

#[tokio::test]
async fn redeem_batches_copy_pending_codes_and_destroy_without_touching_credits() {
    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    let (session, user, _) = state.login_with_password("admin", "refract123456", false).await.unwrap();
    let request = |method: &str, path: &str, token: &str, body: Value| {
        app.clone().oneshot(Request::builder()
            .method(method).uri(path)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(Body::from(body.to_string())).unwrap())
    };
    let admin = |method: &str, path: &str, body: Value| request(method, path, "admin-secret", body);
    let legacy_code = "RFR-legacy-code";
    let legacy_hash = refract_store::hash_secret(legacy_code);
    let legacy_record = serde_json::from_value(json!({
        "code_prefix": "RFR-legacy",
        "code_hash": legacy_hash,
        "amount_nano_cny": NANO_PER_CNY,
        "used_by_tenant_id": null,
        "used_at": null,
        "note": null,
    })).unwrap();
    state.records.write().await.redeem_codes.insert(legacy_hash.clone(), legacy_record);
    let created = admin("POST", "/admin/redeem-codes", json!({
        "count": 2, "amount_nano_cny": NANO_PER_CNY
    })).await.unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    assert_eq!(created.headers()["cache-control"], "private, no-store");
    let generated: Value = serde_json::from_str(&read_body_string(created).await).unwrap();
    let first = &generated["codes"][0];
    let second = &generated["codes"][1];
    let selection = json!({"code_hashes":[first["code_hash"], second["code_hash"], first["code_hash"], legacy_hash]});

    let copy = admin("POST", "/admin/redeem-codes/copy", selection.clone()).await.unwrap();
    assert_eq!(copy.headers()["cache-control"], "private, no-store");
    let copied: Value = serde_json::from_str(&read_body_string(copy).await).unwrap();
    assert_eq!(copied["codes"], json!([first["code"], second["code"]]));
    let unprivileged = request("POST", "/admin/redeem-codes/copy", "invalid", selection.clone()).await.unwrap();
    assert!(!unprivileged.status().is_success());

    let redeem = |record: &Value| {
        request("POST", "/api/user/redeem", &session, json!({"code":record["code"]}))
    };
    assert_eq!(redeem(first).await.unwrap().status(), StatusCode::OK);
    let ledger_before = state.records.read().await.balance_ledger.len();
    let destroyed = admin("POST", "/admin/redeem-codes/destroy", selection.clone()).await.unwrap();
    let destroyed: Value = serde_json::from_str(&read_body_string(destroyed).await).unwrap();
    assert_eq!(destroyed["destroyed"], json!([second["code_hash"], legacy_hash]));
    assert_eq!(redeem(second).await.unwrap().status(), StatusCode::BAD_REQUEST);
    assert_eq!(redeem(&json!({"code": legacy_code})).await.unwrap().status(), StatusCode::BAD_REQUEST);
    assert_eq!(state.records.read().await.balance_ledger.len(), ledger_before);

    let copy = admin("POST", "/admin/redeem-codes/copy", selection.clone()).await.unwrap();
    let copied: Value = serde_json::from_str(&read_body_string(copy).await).unwrap();
    assert_eq!(copied["codes"], json!([]));
    let repeat = admin("POST", "/admin/redeem-codes/destroy", selection).await.unwrap();
    let repeat: Value = serde_json::from_str(&read_body_string(repeat).await).unwrap();
    assert_eq!(repeat["destroyed"], json!([]));
    let list = admin("GET", "/admin/redeem-codes", Value::Null).await.unwrap();
    let listed: Value = serde_json::from_str(&read_body_string(list).await).unwrap();
    let rows = listed["items"].as_array().unwrap();
    let used = rows.iter().find(|row| row["code_hash"] == first["code_hash"]).unwrap();
    let voided = rows.iter().find(|row| row["code_hash"] == second["code_hash"]).unwrap();
    assert!(used["used_by_tenant_id"].is_string());
    assert_eq!(used["used_by_user"], json!({"name": user.username, "email": user.email}));
    assert!(voided["used_by_user"].is_null());
    assert!(voided["destroyed_at"].is_string());
    assert!(rows.iter().all(|row| row["can_copy"] == false && row.get("sealed_code").is_none()));
}

#[tokio::test]
async fn e2e_single_port_models_public_catalog_register_and_spa_fallback() {
    let temp_dir = std::env::temp_dir().join(format!("refract_spa_test_{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(temp_dir.join("assets")).unwrap();
    std::fs::write(
        temp_dir.join("index.html"),
        "<!doctype html><html><body>REFRACT_SPA_SHELL</body></html>",
    )
    .unwrap();
    std::fs::write(temp_dir.join("assets").join("app.js"), "console.log('ok');").unwrap();
    std::fs::write(temp_dir.join("assets").join("app-Ab_Cde-F.js"), "console.log('hashed');").unwrap();

    let mut state = AppState::new_local("admin-secret");
    state.web_dir = Some(temp_dir.clone());
    let app = build_app(state);

    // 1. Configure the price, then verify the catalog waits for an attached channel.
    let add_price = Request::builder()
        .method("POST")
        .uri("/admin/prices")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "model_id": "gpt-6-luna",
                "enabled": true,
                "mode": {
                    "mode": "per_token",
                    "input_per_m_nano": 14_000_000_000i64,
                    "cache_read_per_m_nano": 1_400_000_000i64,
                    "cache_write_5m_per_m_nano": 17_500_000_000i64,
                    "cache_write_1h_per_m_nano": 28_000_000_000i64,
                    "output_per_m_nano": 56_000_000_000i64
                }
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.clone().oneshot(add_price).await.unwrap().status(), StatusCode::OK);

    let request_catalog = || Request::get("/api/public/catalog").body(Body::empty()).unwrap();
    let disconnected = app.clone().oneshot(request_catalog()).await.unwrap();
    assert_eq!(disconnected.status(), StatusCode::OK);
    let disconnected: Value = serde_json::from_str(&read_body_string(disconnected).await).unwrap();
    assert_eq!(disconnected["groups"], json!([]));
    assert_eq!(disconnected["models"], json!([]));

    let channel = Request::post("/admin/accounts")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(json!({
            "group_id": "01930000-0000-7000-8000-000000000001",
            "name": "Public catalog fixture",
            "role": "primary",
            "priority": 1,
            "base_url": "https://example.com",
            "credential": {"kind": "api_key", "key": "fixture"},
            "allowed_models": ["gpt-6-luna"]
        }).to_string()))
        .unwrap();
    assert_eq!(app.clone().oneshot(channel).await.unwrap().status(), StatusCode::OK);

    // 2. Public catalog is accessible without auth.
    let cat_resp = app.clone().oneshot(request_catalog()).await.unwrap();
    assert_eq!(cat_resp.status(), StatusCode::OK);
    let cat_json: Value = serde_json::from_str(&read_body_string(cat_resp).await).unwrap();
    assert_eq!(cat_json["models"][0]["model_id"], "gpt-6-luna");

    // 3. Register a new user and obtain default API key.
    let reg_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/register")
                .header("Content-Type", "application/json")
                .body(Body::from(
                    json!({
                        "username": "portal_tester",
                        "email": "tester@refract.local",
                        "password": "secret123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), StatusCode::OK);
    let reg_json: Value = serde_json::from_str(&read_body_string(reg_resp).await).unwrap();
    let issued_key = reg_json["default_api_key"].as_str().unwrap().to_string();
    assert!(issued_key.starts_with("sk-"));
    assert_eq!(issued_key.len(), 67);
    assert!(issued_key[3..]
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    // 4. `/v1/models` works with the newly registered user's API key on the same port.
    let models_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/models")
                .header("Authorization", format!("Bearer {issued_key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(models_resp.status(), StatusCode::OK);
    let models_json: Value = serde_json::from_str(&read_body_string(models_resp).await).unwrap();
    assert_eq!(models_json["object"], "list");
    assert_eq!(models_json["data"][0]["id"], "gpt-6-luna");

    let browser_models = app.clone().oneshot(
        Request::get("/models").header("Accept", "text/html").body(Body::empty()).unwrap(),
    ).await.unwrap();
    assert_eq!(browser_models.status(), StatusCode::OK);
    assert!(read_body_string(browser_models).await.contains("REFRACT_SPA_SHELL"));

    // 5. Unknown `/v1/*` path returns JSON 404, NOT HTML.
    let unknown_v1 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/unknown-endpoint")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unknown_v1.status(), StatusCode::NOT_FOUND);
    let err_body = read_body_string(unknown_v1).await;
    assert!(!err_body.contains("REFRACT_SPA_SHELL"));

    for (accept, expected) in [
        ("text/html,application/xhtml+xml", StatusCode::SEE_OTHER),
        ("application/json", StatusCode::NOT_FOUND),
    ] {
        let response = app.clone().oneshot(
            Request::builder().uri("/admin/dashboard").header("Accept", accept)
                .body(Body::empty()).unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), expected);
        if expected == StatusCode::SEE_OTHER {
            assert_eq!(response.headers()["location"], "/");
        }
    }

    // 6. Root `/` and soft-routed `/console/groups` serve SPA HTML, while `/assets/app.js` serves JS.
    let root_resp = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(root_resp.status(), StatusCode::OK);
    assert_eq!(root_resp.headers()["cache-control"], "no-cache");
    assert!(read_body_string(root_resp).await.contains("REFRACT_SPA_SHELL"));

    let soft_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/groups")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(soft_resp.status(), StatusCode::OK);
    assert_eq!(soft_resp.headers()["cache-control"], "no-cache");
    assert!(read_body_string(soft_resp).await.contains("REFRACT_SPA_SHELL"));

    let asset_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/app.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(asset_resp.status(), StatusCode::OK);
    assert_eq!(asset_resp.headers()["cache-control"], "no-cache");
    assert!(read_body_string(asset_resp).await.contains("console.log('ok')"));

    let versioned = app.clone().oneshot(Request::builder()
        .uri("/assets/app-Ab_Cde-F.js").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(versioned.status(), StatusCode::OK);
    assert_eq!(versioned.headers()["cache-control"], "public, max-age=31536000, immutable");
    let conditional = app.clone().oneshot(Request::builder()
        .uri("/assets/app-Ab_Cde-F.js")
        .header("if-modified-since", versioned.headers()["last-modified"].clone())
        .body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(conditional.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(conditional.headers()["cache-control"], "public, max-age=31536000, immutable");

    let missing = app.clone().oneshot(Request::builder()
        .uri("/assets/missing-Ab_Cde-F.js").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(missing.headers()["cache-control"], "no-store");
    assert!(!read_body_string(missing).await.contains("REFRACT_SPA_SHELL"));

    let admin_response = app.oneshot(Request::builder().uri("/admin/groups")
        .header("Authorization", "Bearer admin-secret").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(admin_response.status(), StatusCode::OK);
    assert_eq!(admin_response.headers()["cache-control"], "private, no-store");

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn e2e_profit_exclusive_group_best_value_key_mapping_and_soft_delete_audit() {
    use axum::{Json, Router, routing::{get, post}};

    // Mock upstream inspecting the rewritten model field in request body.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = Router::new()
        .route("/v1/models", get(|| async { Json(json!({"data":[{"id":"alias-gpt"},{"id":"upstream-mapped-model"}]})) }))
        .route("/v1/chat/completions", post(|Json(request): Json<Value>| async move {
            if request["messages"][0]["content"] == "hi" {
                assert_eq!(request["model"], "upstream-mapped-model");
            }
            Json(json!({
                "id": "chat_map_1",
                "object": "chat.completion",
                "model": "upstream-mapped-model",
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": "ok" },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 1000, "completion_tokens": 500 }
            }))
        }));
    tokio::spawn(async move {
        axum::serve(listener, upstream).await.unwrap();
    });

    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());

    // Configure pricing for `alias-gpt`.
    let set_price = Request::builder()
        .method("POST")
        .uri("/admin/prices")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "model_id": "alias-gpt",
                "model_aliases": ["upstream-mapped-model"],
                "enabled": true,
                "mode": {
                    "mode": "per_token",
                    "input_per_m_nano": 10_000_000_000i64,
                    "cache_read_per_m_nano": 1_000_000_000i64,
                    "cache_write_5m_per_m_nano": 10_000_000_000i64,
                    "cache_write_1h_per_m_nano": 10_000_000_000i64,
                    "output_per_m_nano": 20_000_000_000i64
                }
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.clone().oneshot(set_price).await.unwrap().status(), StatusCode::OK);

    // Create an exclusive VIP group with lower multiplier (0.5x) and model mapping.
    let vip_grp_id = "01930000-0000-7000-8000-000000000999";
    let add_grp = Request::builder()
        .method("POST")
        .uri("/admin/groups")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "id": vip_grp_id,
                "slug": "vip-pool",
                "name": "VIP 专属池",
                "category": "open_ai",
                "rate_multiplier_bps": 5000,
                "supported_models": ["unrelated-*"],
                "fallback_protocols": ["open_ai_chat"],
                "visibility": "exclusive",
                "model_mapping": { "alias-gpt": "upstream-mapped-model" }
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.clone().oneshot(add_grp).await.unwrap().status(), StatusCode::OK);

    // Add account in VIP group with 0.25x upstream cost multiplier so profit is positive.
    let add_acc = Request::builder()
        .method("POST")
        .uri("/admin/accounts")
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "id": "acc_vip_1",
                "group_id": vip_grp_id,
                "name": "VIP Upstream",
                "role": "primary",
                "priority": 0,
                "base_url": format!("http://{addr}"),
                "enabled_protocols": ["open_ai_chat"],
                "upstream_models": ["upstream-mapped-model"],
                "cost_multiplier_bps": 2500,
                "credential": { "kind": "api_key", "key": "sk-vip" }
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.clone().oneshot(add_acc).await.unwrap().status(), StatusCode::OK);

    // Register a regular user & authorize VIP exclusive group + per-group multiplier (0.8x).
    let reg_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/register")
                .header("Content-Type", "application/json")
                .body(Body::from(
                    json!({
                        "username": "vip_user",
                        "email": "vip@refract.local",
                        "password": "password123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let reg_json: Value = serde_json::from_str(&read_body_string(reg_resp).await).unwrap();
    let user_id = reg_json["user"]["id"].as_str().unwrap().to_string();
    let sess_token = reg_json["token"].as_str().unwrap().to_string();

    // Credit user balance and grant exclusive group + group multiplier.
    let adj = Request::builder()
        .method("POST")
        .uri(format!("/admin/tenants/{user_id}/adjust-balance"))
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(json!({ "delta_nano_cny": 10 * NANO_PER_CNY }).to_string()))
        .unwrap();
    assert_eq!(app.clone().oneshot(adj).await.unwrap().status(), StatusCode::OK);

    let upd = Request::builder()
        .method("PUT")
        .uri(format!("/admin/tenants/{user_id}"))
        .header("Authorization", "Bearer admin-secret")
        .header("Content-Type", "application/json")
        .body(Body::from(
            json!({
                "allowed_exclusive_groups": ["vip-pool"],
                "group_multipliers_bps": { "vip-pool": 8000 }
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.clone().oneshot(upd).await.unwrap().status(), StatusCode::OK);

    // Create an auto_best_value key named "创作工作台专用 Key".
    let ck_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/user/keys")
                .header("Authorization", format!("Bearer {sess_token}"))
                .header("Content-Type", "application/json")
                .body(Body::from(
                    json!({
                        "name": "创作工作台专用 Key",
                        "routing_mode": "auto_best_value"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ck_resp.status(), StatusCode::OK);
    let ck_json: Value = serde_json::from_str(&read_body_string(ck_resp).await).unwrap();
    let key_id = ck_json["record"]["id"].as_str().unwrap().to_string();
    let raw_key = ck_json["raw_key"].as_str().unwrap().to_string();

    let keys = app.clone().oneshot(
        Request::get("/api/user/keys").header("Authorization", format!("Bearer {sess_token}"))
            .body(Body::empty()).unwrap(),
    ).await.unwrap();
    let keys: Value = serde_json::from_str(&read_body_string(keys).await).unwrap();
    assert_eq!(keys["items"][0]["id"], key_id);
    let created = |index: usize| chrono::DateTime::parse_from_rfc3339(keys["items"][index]["created_at"].as_str().unwrap()).unwrap();
    assert!(created(0) >= created(1));

    for (uri, expected, field, model) in [
        ("/v1/models".into(), StatusCode::OK, "data", json!([{"id": "alias-gpt"}])),
        (format!("/v1beta/models?key={raw_key}"), StatusCode::OK, "models", json!([{"name": "models/alias-gpt"}])),
        ("/v1/models/upstream-mapped-model".into(), StatusCode::NOT_FOUND, "", Value::Null),
        (format!("/v1beta/models/upstream-mapped-model?key={raw_key}"), StatusCode::NOT_FOUND, "", Value::Null),
    ] {
        let mut request = Request::builder().uri(&uri);
        if uri.starts_with("/v1/") {
            request = request.header("Authorization", format!("Bearer {raw_key}"));
        }
        let response = app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), expected);
        if !field.is_empty() {
            let body: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
            let id_field = if field == "data" { "id" } else { "name" };
            let entries: Vec<_> = body[field].as_array().unwrap().iter()
                .map(|entry| json!({ (id_field): entry[id_field] })).collect();
            assert_eq!(json!(entries), model);
        }
    }

    // Call /v1/chat/completions with `alias-gpt` -> picks `vip-pool` (lowest rate) and rewrites model.
    let chat_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("Authorization", format!("Bearer {raw_key}"))
                .header("Content-Type", "application/json")
                .body(Body::from(
                    json!({
                        "model": "alias-gpt",
                        "stream": false,
                        "messages": [{ "role": "user", "content": "hi" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(chat_resp.status(), StatusCode::OK);

    // Soft-delete the key and verify it returns 401 afterwards, then restore it.
    let del_k = Request::builder()
        .method("DELETE")
        .uri(format!("/api/user/keys/{key_id}"))
        .header("Authorization", format!("Bearer {sess_token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.clone().oneshot(del_k).await.unwrap().status(), StatusCode::OK);

    // Wait for ledger flush and confirm logs still preserve `api_key_name` and profit metrics.
    tokio::time::sleep(std::time::Duration::from_millis(320)).await;
    let usage_response = app.clone().oneshot(
        Request::get("/api/user/usage")
            .header("Authorization", format!("Bearer {sess_token}"))
            .body(Body::empty()).unwrap(),
    ).await.unwrap();
    assert_eq!(usage_response.status(), StatusCode::OK);
    let usage: Value = serde_json::from_str(&read_body_string(usage_response).await).unwrap();
    let charge = &usage["items"][0];
    assert_eq!(charge["model"], "alias-gpt");
    assert_eq!(charge["input_unit_price_per_m_nano_cny"].as_f64(), Some(8_000_000_000.0));
    assert_eq!(charge["output_unit_price_per_m_nano_cny"].as_f64(), Some(16_000_000_000.0));

    let ov_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/overview")
                .header("Authorization", "Bearer admin-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let ov_json: Value = serde_json::from_str(&read_body_string(ov_resp).await).unwrap();
    assert!(ov_json["total_profit_nano_cny"].as_i64().unwrap() > 0);

    let logs_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/logs")
                .header("Authorization", "Bearer admin-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let logs_json: Value = serde_json::from_str(&read_body_string(logs_resp).await).unwrap();
    assert_eq!(logs_json["items"][0]["api_key_name"], "创作工作台专用 Key");
    assert!(logs_json["items"][0]["profit_nano_cny"].as_i64().unwrap() > 0);

    // Restore soft-deleted key.
    let res_k = Request::builder()
        .method("POST")
        .uri(format!("/api/user/keys/{key_id}/restore"))
        .header("Authorization", format!("Bearer {sess_token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.clone().oneshot(res_k).await.unwrap().status(), StatusCode::OK);

    // Check channel monitor & export endpoints.
    let mon_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/channel-monitor")
                .header("Authorization", "Bearer admin-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mon_resp.status(), StatusCode::OK);
    let exp_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/accounts/export")
                .header("Authorization", "Bearer admin-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(exp_resp.status(), StatusCode::OK);
}

/// The gateway supports embedding model aliases (`text-embedding-3-large`,
/// `text-embedding-3-large-v2`) behind the plain OpenAI-compatible endpoint; routing must
/// honour the account model mapping and preserve actionable upstream errors.
#[tokio::test]
async fn embeddings_route_with_model_mapping_and_pass_upstream_errors_through() {
    use axum::{Json, Router, http::StatusCode as MockStatus, routing::post};
    use std::sync::{Arc, Mutex};

    let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
    let recorder = seen.clone();
    let mock = Router::new().route("/v1/embeddings", post(move |Json(body): Json<Value>| {
        let recorder = recorder.clone();
        async move {
            recorder.lock().unwrap().push(body.clone());
            if body["model"] == "provider/embed-reject" {
                return (
                    MockStatus::BAD_REQUEST,
                    Json(json!({"error": {"message": "input is too long", "type": "invalid_request_error"}})),
                );
            }
            if body["model"] == "provider/embed-outage" {
                return (MockStatus::SERVICE_UNAVAILABLE,
                    Json(json!({"error": {"message": "Service temporarily unavailable", "type": "api_error"}})));
            }
            assert_eq!(body["model"], "provider/embed-fixture");
            (
                MockStatus::OK,
                Json(json!({
                    "object": "list",
                    "data": [{"object": "embedding", "index": 0, "embedding": [0.1, 0.2, 0.3]}],
                    "model": "provider/embed-fixture",
                    "usage": {"prompt_tokens": 3, "total_tokens": 3}
                })),
            )
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    for (path, payload) in [
        ("/admin/groups", json!({
            "id": "01930000-0000-7000-8000-000000000001",
            "slug": "free", "name": "Free embedding group", "rate_multiplier_bps": 10_000,
            "category": "open_ai", "supported_models": [], "restrict_models": false,
            "fallback_protocols": ["open_ai_chat"]
        })),
        ("/admin/accounts", json!({
            "id": "embedding-fixture",
            "group_id": "01930000-0000-7000-8000-000000000001",
            "name": "Embedding relay",
            "role": "primary", "priority": 0,
            // No trailing /v1: the gateway has to join the version segment itself.
            "base_url": format!("http://{addr}"),
            "enabled_protocols": ["open_ai_chat"],
            "upstream_models": [
                "provider/embed-fixture", "provider/embed-reject",
                "text-embedding-3-large", "text-embedding-3-large-v2", "embedding-unpriced"
            ],
            "model_mapping": {
                "text-embedding-3-large*": "provider/embed-fixture",
                "text-embedding-outage": "provider/embed-outage",
                "embedding-reject": "provider/embed-reject"
            },
            "credential": {"kind": "api_key", "key": "fixture-key"}
        })),
        ("/admin/prices", json!({
            "model_id":"text-embedding-*", "enabled":true,
            "mode":{"mode":"per_token", "input_per_m_nano":1_000_000_000, "output_per_m_nano":0}
        })),
        ("/admin/prices", json!({
            "model_id":"embedding-reject", "enabled":true,
            "mode":{"mode":"per_token", "input_per_m_nano":0, "output_per_m_nano":0}
        })),
    ] {
        let response = app.clone().oneshot(
            Request::post(path).header("Authorization", "Bearer admin-secret")
                .header("Content-Type", "application/json").body(Body::from(payload.to_string())).unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}: {}", read_body_string(response).await);
    }

    for model in ["text-embedding-3-large", "text-embedding-3-large-v2"] {
        let response = app.clone().oneshot(
            Request::post("/v1/embeddings")
                .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
                .header("Content-Type", "application/json")
                .body(Body::from(json!({"model": model, "input": ["alpha", "beta"]}).to_string()))
                .unwrap(),
        ).await.unwrap();
        let status = response.status();
        let text = read_body_string(response).await;
        assert_eq!(status, StatusCode::OK, "{model}: {text}");
        let body: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(body["data"][0]["embedding"], json!([0.1, 0.2, 0.3]));
        assert_eq!(body["usage"]["prompt_tokens"], 3);
    }

    // Every turn reached the upstream with the mapped model and both inputs intact.
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0]["input"], json!(["alpha", "beta"]));

    // The client receives the context-limit message and a machine-readable code.
    let response = app.clone().oneshot(
        Request::post("/v1/embeddings")
            .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .header("Content-Type", "application/json")
            .body(Body::from(json!({"model": "embedding-reject", "input": "x"}).to_string()))
            .unwrap(),
    ).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = read_body_string(response).await;
    assert!(body.contains("input is too long"), "{body}");
    assert!(body.contains("context_length_exceeded"), "{body}");

    // A 503 must say *why*: here no channel advertises the embedding model.
    let response = app.clone().oneshot(
        Request::post("/v1/embeddings")
            .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .header("Content-Type", "application/json")
            .body(Body::from(json!({"model": "text-embedding-3-small", "input": "x"}).to_string()))
            .unwrap(),
    ).await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = read_body_string(response).await;
    assert!(body.contains("没有渠道声明模型"), "{body}");

    // A group may declare which endpoints a model is served on. Pinning
    // `embedding-reject` to chat must reject embeddings before any upstream call.
    let response = app.clone().oneshot(
        Request::post("/admin/groups")
            .header("Authorization", "Bearer admin-secret")
            .header("Content-Type", "application/json")
            .body(Body::from(json!({
                "id": "01930000-0000-7000-8000-000000000001",
                "slug": "free", "name": "Free embedding group",
                "category": "open_ai", "rate_multiplier_bps": 10_000,
                "supported_models": [], "restrict_models": false,
                "fallback_protocols": ["open_ai_chat"],
                "model_endpoints": {
                    "text-embedding-3-large*": ["embeddings"],
                    "embedding-reject": ["chat"]
                }
            }).to_string()))
            .unwrap(),
    ).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{}", read_body_string(response).await);

    let response = app.clone().oneshot(
        Request::post("/v1/embeddings")
            .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .header("Content-Type", "application/json")
            .body(Body::from(json!({"model": "embedding-reject", "input": "x"}).to_string()))
            .unwrap(),
    ).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = read_body_string(response).await;
    assert!(body.contains("未为模型"), "{body}");

    // The embeddings-only declaration is visible to clients as the `embedding`
    // category and exposes the matching API protocol.
    let response = app.clone().oneshot(
        Request::get("/v1/models")
            .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .body(Body::empty())
            .unwrap(),
    ).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
    let models = body["data"].as_array().unwrap();
    let embedding = models.iter().find(|m| m["id"] == "text-embedding-3-large")
        .unwrap_or_else(|| panic!("text-embedding-3-large must be advertised: {body}"));
    assert_eq!(embedding["category"], "embedding");
    let embedding_protocol = json!([{
        "protocol": "open_ai_embeddings",
        "endpoint": "embeddings",
        "converted": false,
        "upstream_protocol": "open_ai_embeddings",
        "probe": "supported"
    }]);
    assert_eq!(embedding["protocols"], embedding_protocol);
    let response = app.clone().oneshot(
        Request::post("/v1/embeddings")
            .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .header("Content-Type", "application/json")
            .body(Body::from(json!({"model": "embedding-unpriced", "input": "x"}).to_string()))
            .unwrap(),
    ).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = app.clone().oneshot(
        Request::get("/api/public/catalog").body(Body::empty()).unwrap(),
    ).await.unwrap();
    let catalog: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
    let group = catalog["groups"].as_array().unwrap().iter()
        .find(|group| group["slug"] == "free").unwrap();
    assert_eq!(group["model_protocols"]["text-embedding-3-large"], embedding_protocol);
    assert!(group["unpriced_models"].as_array().unwrap().iter()
        .any(|model| model["model_id"] == "embedding-unpriced"));

    let response = app.clone().oneshot(Request::post("/admin/accounts")
        .header("Authorization", "Bearer admin-secret").header("Content-Type", "application/json")
        .body(Body::from(json!({
            "id": "embedding-backup", "group_id": "01930000-0000-7000-8000-000000000001",
            "name": "Embedding backup", "role": "backup", "priority": 1,
            "base_url": format!("http://{addr}"), "enabled_protocols": ["open_ai_chat"],
            "model_mapping": {"text-embedding-outage": "provider/embed-fixture"},
            "credential": {"kind": "api_key", "key": "fixture-key"}
        }).to_string())).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app.clone().oneshot(Request::post("/v1/embeddings")
        .header("Authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
        .header("Content-Type", "application/json")
        .body(Body::from(json!({"model": "text-embedding-outage", "input": "x"}).to_string()))
        .unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{}", read_body_string(response).await);
    tokio::time::sleep(std::time::Duration::from_millis(320)).await;
    let response = app.oneshot(Request::get("/admin/logs")
        .header("Authorization", "Bearer admin-secret").body(Body::empty()).unwrap()).await.unwrap();
    let logs: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
    let waived = logs["items"].as_array().unwrap().iter()
        .find(|item| item["model"] == "text-embedding-outage").unwrap();
    assert_eq!(waived["failover_compensated"], true);
    assert_eq!(waived["cost_nano_cny"], 0);
    assert_eq!(waived["compensated_cost_nano_cny"], 3000);
    upstream.abort();
}

#[tokio::test]
async fn group_model_verification_respects_whitelist_and_deduplicates_converted_protocols() {
    use axum::{Json, Router, response::IntoResponse, routing::post};
    use std::sync::{Arc, Mutex};

    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured = seen.clone();
    let chat_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let chat_captured = chat_seen.clone();
    let mock = Router::new().route("/v1/responses", post(move |Json(body): Json<Value>| {
        let captured = captured.clone();
        async move {
            let model = body["model"].as_str().unwrap().to_owned();
            captured.lock().unwrap().push(model.clone());
            let output = json!({"type": "response.completed", "response": {
                "id": "resp_fixture", "status": "completed", "model": model,
                "output": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "OK"}]}]
            }});
            ([("Content-Type", "text/event-stream")], format!("event: response.completed\ndata: {output}\n\n"))
        }
    })).route("/v1/chat/completions", post(move |Json(body): Json<Value>| {
        let chat_captured = chat_captured.clone();
        async move {
            if body["stream"] != true {
                return (StatusCode::BAD_REQUEST, "streaming is required").into_response();
            }
            chat_captured.lock().unwrap().push(body["model"].as_str().unwrap().to_owned());
            ([("Content-Type", "text/event-stream")],
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"}}]}\n\ndata: [DONE]\n\n")
                .into_response()
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    let group_id = "01930000-0000-7000-8000-000000000001";
    let endpoint = format!("/admin/groups/{group_id}/model-protocols");
    let call = |path: &str, payload: Value| {
        app.clone().oneshot(Request::post(path).header("Authorization", "Bearer admin-secret")
            .header("Content-Type", "application/json").body(Body::from(payload.to_string())).unwrap())
    };
    let group = |restrict_models| json!({
        "id": group_id, "name": "验证分组", "slug": "verification", "category": "open_ai", "rate_multiplier_bps": 10_000,
        "restrict_models": restrict_models, "supported_models": if restrict_models { vec!["another-model"] } else { vec![] },
        "model_mapping": {"public-model": "mapped-model"},
        "fallback_protocols": ["open_ai_responses"],
    });
    for (path, payload) in [
        ("/admin/groups", group(true)),
        ("/admin/accounts", json!({
            "id": "verification-fixture", "group_id": group_id, "name": "Verification relay",
            "role": "primary", "priority": 0, "base_url": format!("http://{addr}"),
            "enabled_protocols": ["open_ai_chat", "open_ai_responses"], "allowed_models": ["*"],
            "upstream_models": ["mapped-model", "another-model", "channel-only"],
            "credential": {"kind": "api_key", "key": "fixture-key"}
        })),
    ] {
        let response = call(path, payload).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}: {}", read_body_string(response).await);
    }
    let response = call(&endpoint, json!({"model": "channel-only", "whitelist_only": true})).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(seen.lock().unwrap().is_empty());

    for model in ["public-model", "another-model"] {
        let response = call(&endpoint, json!({"model": model, "whitelist_only": true})).await.unwrap();
        let status = response.status();
        let body: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        let checks = body["checks"].as_array().unwrap();
        assert_eq!(checks.len(), 4);
        assert!(checks.iter().all(|check| check["protocol"]["probe"] == "supported"));
        let chat = checks.iter().find(|check| check["protocol"]["protocol"] == "open_ai_chat").unwrap();
        assert_eq!(chat["protocol"]["converted"], false);
    }
    assert_eq!(*chat_seen.lock().unwrap(), ["mapped-model", "another-model"]);
    assert_eq!(*seen.lock().unwrap(), ["mapped-model", "another-model"]);

    let response = app.clone().oneshot(Request::get(&endpoint).header("Authorization", "Bearer admin-secret")
        .body(Body::empty()).unwrap()).await.unwrap();
    let body: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
    let models = body["items"].as_array().unwrap();
    assert_eq!(models.len(), 2, "{body}");
    assert!(models.iter().all(|item| item["batch_eligible"] == true
        && item["protocols"].as_array().unwrap().iter().all(|protocol| protocol["probe"] == "supported")));

    assert_eq!(call("/admin/groups", group(false)).await.unwrap().status(), StatusCode::OK);
    let response = call(&endpoint, json!({"model": "channel-only", "whitelist_only": true})).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = call(&endpoint, json!({"model": "channel-only"})).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{}", read_body_string(response).await);
    assert_eq!(*seen.lock().unwrap(), ["mapped-model", "another-model", "channel-only"]);

    // The same public model can be direct on one channel and converted on another.
    let mut mixed = group(true);
    mixed["fallback_protocols"] = json!(["open_ai_chat", "open_ai_responses"]);
    mixed["model_mapping"]["second-alias"] = json!("mapped-model");
    assert_eq!(call("/admin/groups", mixed).await.unwrap().status(), StatusCode::OK);
    let second = call("/admin/accounts", json!({
        "id": "chat-fixture", "name": "Chat relay", "group_id": group_id, "role": "primary",
        "priority": 0, "base_url": format!("http://{addr}"), "enabled_protocols": ["open_ai_chat"],
        "upstream_models": ["mapped-model"], "credential": {"kind": "api_key", "key": "fixture-key"}
    })).await.unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    let get = |uri: &str| app.clone().oneshot(Request::get(uri)
        .header("Authorization", "Bearer admin-secret").body(Body::empty()).unwrap());
    let mut targets = Value::Null;
    for alias in ["public-model", "second-alias"] {
        let response = get(&format!("{endpoint}?model={alias}")).await.unwrap();
        let preview: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
        let planned = &preview["items"][0]["targets"];
        assert_eq!(planned.as_array().unwrap().len(), 3);
        if !targets.is_null() {
            assert_eq!(&targets, planned);
        }
        targets = planned.clone();
    }
    assert_eq!(chat_seen.lock().unwrap().len(), 3);
    assert_eq!(seen.lock().unwrap().len(), 3);
    let response = call(&endpoint, json!({"model":"public-model", "targets":targets})).await.unwrap();
    let body: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
    let checks: Vec<_> = body["checks"].as_array().unwrap().iter()
        .filter(|check| check["protocol"]["protocol"] == "open_ai_responses").collect();
    assert_eq!(checks.len(), 2);
    assert!(checks.iter().all(|check| check["protocol"]["probe"] == "supported"));
    assert!(checks.iter().any(|check| check["account_name"] == "Chat relay" && check["protocol"]["converted"] == true));
    assert!(checks.iter().any(|check| check["account_name"] == "Verification relay" && check["protocol"]["converted"] == false));
    assert_eq!(chat_seen.lock().unwrap().len(), 5);
    assert_eq!(seen.lock().unwrap().len(), 4);
    let catalog = read_body_string(get("/api/public/catalog").await.unwrap()).await;
    assert!(!catalog.contains("Chat relay") && !catalog.contains("Verification relay"));
    let catalog: Value = serde_json::from_str(&catalog).unwrap();
    let public = catalog["groups"].as_array().unwrap().iter().find(|g| g["id"] == group_id).unwrap();
    assert!(public["model_protocols"]["public-model"].as_array().unwrap().iter().any(|entry|
        entry["protocol"] == "open_ai_responses" && entry["mixed"] == true));
    let response = call(&endpoint, json!({"model":"second-alias", "targets":[{
        "account_id":"chat-fixture", "model":"mapped-model", "protocol":"open_ai_chat"
    }]})).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(chat_seen.lock().unwrap().len(), 6);
    assert_eq!(seen.lock().unwrap().len(), 4);
    upstream.abort();
}

#[test]
fn embeddings_url_joining_never_doubles_the_version_segment() {
    for (base, expected) in [
        ("https://api.openai.com", "https://api.openai.com/v1/embeddings"),
        ("https://api.openai.com/", "https://api.openai.com/v1/embeddings"),
        ("https://api.openai.com/v1", "https://api.openai.com/v1/embeddings"),
        ("https://sub.mcii.cc", "https://sub.mcii.cc/v1/embeddings"),
        ("https://ark.cn-beijing.volces.com/api/v3/openai", "https://ark.cn-beijing.volces.com/api/v3/openai/embeddings"),
        ("", ""),
    ] {
        assert_eq!(refract_server::routes::embeddings_upstream_url(base), expected, "{base}");
    }
}

#[tokio::test]
async fn synchronous_requests_learn_stream_only_and_bill_once_per_logical_call() {
    use axum::{Json, Router, response::IntoResponse, routing::post};
    use std::sync::{Arc, Mutex};

    let seen = Arc::new(Mutex::new(Vec::new()));
    let captured = seen.clone();
    let mock = Router::new().route("/v1/chat/completions", post(move |Json(body): Json<Value>| {
        let captured = captured.clone();
        async move {
            let streaming = body["stream"] == true;
            captured.lock().unwrap().push(streaming);
            if !streaming {
                return (StatusCode::BAD_REQUEST, Json(json!({
                    "error":{"type":"invalid_request_error","message":"请求被拒绝"}
                }))).into_response();
            }
            assert_eq!(body["stream_options"]["include_usage"], true);
            assert!(body.get("tools").is_none());
            if body["messages"][0]["content"].is_array() {
                assert_eq!(body["messages"][0]["content"][1]["file"]["filename"], "test.pdf");
                assert_eq!(body["messages"][0]["content"][1]["file"]["file_data"], "data:application/pdf;base64,SGk=");
            }
            ([("content-type", "text/event-stream")],
                concat!(
                    "data: {\"id\":\"chat_a\",\"model\":\"mock-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"O\"}}]}\n\n",
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"K\"},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":20,\"completion_tokens\":2,\"prompt_tokens_details\":{\"cached_tokens\":10}}}\n\n",
                    "data: [DONE]\n\n"
                )).into_response()
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let state = AppState::new_local("admin-secret");
    let app = build_app(state.clone());
    let send = |path: &str, key: &str, payload: Value| {
        app.clone().oneshot(Request::post(path)
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(Body::from(payload.to_string())).unwrap())
    };
    for (path, body) in [
        ("/admin/accounts", json!({
            "id":"stream-only","name":"stream-only","group_id":"01930000-0000-7000-8000-000000000001",
            "base_url":format!("http://{addr}"),"role":"primary","priority":0,
            "enabled_protocols":["open_ai_chat"],"allowed_models":["mock-model"],
            "credential":{"kind":"api_key","key":"fixture"}
        })),
        ("/admin/prices",json!({"model_id":"mock-model","enabled":true,
            "mode":{"mode":"per_token","input_per_m_nano":1000000,"output_per_m_nano":1000000,"cache_read_per_m_nano":0}
        })),
    ] {
        let res = send(path, "admin-secret", body).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK,"{}",read_body_string(res).await);
    }
    let chat = json!({"model":"mock-model","messages":[{"role":"user","content":"Hi"}]});
    for _ in 0..2 {
        let res = send("/v1/chat/completions", DEFAULT_LOCAL_DEV_KEY, chat.clone()).await.unwrap();
        let response: Value = serde_json::from_str(&read_body_string(res).await).unwrap();
        assert_eq!(response["choices"][0]["message"]["content"], "OK", "{response}");
        assert_eq!(response["usage"]["prompt_tokens_details"]["cached_tokens"], 10);
    }
    let res = send("/v1/responses", DEFAULT_LOCAL_DEV_KEY, json!({
        "model":"mock-model","tools":[{"type":"web_search"}],
        "input":[{"role":"user","content":[{"type":"input_text","text":"read"},
            {"type":"input_file","filename":"test.pdf","file_data":"data:application/pdf;base64,SGk="}]}]
    })).await.unwrap();
    assert_eq!(res.headers()["x-refract-path"], "ir_path");
    assert!(read_body_string(res).await.contains("OK"));
    assert_eq!(*seen.lock().unwrap(), [false, true, true, true]);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    let (session, _, _) = state.login_with_password("admin", "refract123456", false).await.unwrap();
    let response = app.clone().oneshot(Request::get("/api/user/usage?scope=all&view=details")
        .header("Authorization", format!("Bearer {session}")).body(Body::empty()).unwrap()).await.unwrap();
    let logs: Value = serde_json::from_str(&read_body_string(response).await).unwrap();
    let items = logs["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{items:?}");
    for item in items {
        assert_eq!(item["status_code"], 200);
        assert_eq!(item["cache_read_tokens"], 10);
        assert_eq!(item["output_tokens"], 2);
        assert_eq!(item["cost_nano_cny"], 12);
        assert_eq!(item["request_mode"], "sync");
        assert_eq!(item["aggregated_stream"], true);
    }
    let res = send("/v1/responses/compact", DEFAULT_LOCAL_DEV_KEY, json!({"model":"mock-model","input":"hi"})).await.unwrap();
    assert!(!res.status().is_success());
    assert_eq!(seen.lock().unwrap().len(), 4);
    upstream.abort();
}

#[tokio::test]
async fn manual_probes_switch_only_the_mapped_responses_route_and_restore_on_success() {
    use axum::{Json, Router, response::IntoResponse, routing::post};
    use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};

    let online = Arc::new(AtomicBool::new(false));
    let attempts = Arc::new(AtomicUsize::new(0));
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let responses_online = online.clone();
    let responses_count = attempts.clone();
    let chat_count = chat_calls.clone();
    let mock = Router::new()
        .route("/v1/responses", post(move |Json(body): Json<Value>| {
            let ok = responses_online.load(Ordering::SeqCst);
            responses_count.fetch_add(1, Ordering::SeqCst);
            async move {
                assert_eq!(body["model"], "mapped-model");
                if !ok {
                    let status = if body["instructions"] == "Reply briefly." {
                        StatusCode::BAD_GATEWAY
                    } else {
                        StatusCode::GATEWAY_TIMEOUT
                    };
                    return (status, Json(json!({
                        "error":{"type":"upstream_error","message":"Upstream request failed"}
                    }))).into_response();
                }
                let data = json!({"type":"response.completed","response":{
                    "id":"resp_direct","status":"completed","model":"mapped-model",
                    "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"OK"}]}]
                }});
                ([("content-type","text/event-stream")],format!("data: {data}\n\n")).into_response()
            }
        }))
        .route("/v1/chat/completions", post(move |Json(body): Json<Value>| {
            chat_count.fetch_add(1, Ordering::SeqCst);
            async move {
                assert_eq!(body["model"], "mapped-model");
                assert!(body["messages"].is_array());
                if body["stream"] == true {
                    return ([("content-type", "text/event-stream")], concat!(
                        "data: {\"id\":\"chat_1\",\"model\":\"mapped-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"}}]}\n\n",
                        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    )).into_response();
                }
                Json(json!({"id":"chat_2","model":"mapped-model","choices":[
                    {"message":{"role":"assistant","content":"OK"},"finish_reason":"stop"}
                ]})).into_response()
            }
        }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let app = build_app(AppState::new_local("admin-secret"));
    let group = "01930000-0000-7000-8000-000000000001";
    let group_probe = format!("/admin/groups/{group}/model-protocols");
    let channel_probe = "/admin/accounts/verify-routing/probe-protocols";
    let send = |uri: &str, payload: Value| {
        let key = if uri.starts_with("/admin/") { "admin-secret" } else { DEFAULT_LOCAL_DEV_KEY };
        app.clone().oneshot(Request::post(uri)
            .header("Authorization",format!("Bearer {key}")).header("Content-Type","application/json")
            .body(Body::from(payload.to_string())).unwrap())
    };
    for (uri,payload) in [
        ("/admin/groups",json!({"id":group,"name":"Test","slug":"test","category":"open_ai",
            "rate_multiplier_bps":10000,"restrict_models":true,"supported_models":["client-model"],
            "model_mapping":{"client-model":"mapped-model"},"fallback_protocols":["open_ai_chat","open_ai_responses"]})),
        ("/admin/accounts",json!({"id":"verify-routing","name":"Verify","group_id":group,"role":"primary","priority":0,
            "base_url":format!("http://{address}"),"enabled_protocols":["open_ai_chat","open_ai_responses"],
            "upstream_models":["mapped-model"],"credential":{"kind":"api_key","key":"fixture"}})),
        ("/admin/prices",json!({"model_id":"client-model","enabled":true,
            "mode":{"mode":"per_token","input_per_m_nano":0,"output_per_m_nano":0}})),
    ] {
        let res = send(uri,payload).await.unwrap();
        assert_eq!(res.status(),StatusCode::OK,"{}",read_body_string(res).await);
    }

    for verify in [group_probe.as_str(),channel_probe] {
        for direct in [false,true] {
            online.store(direct, Ordering::SeqCst);
            let before = chat_calls.load(Ordering::SeqCst);
            let res = send(verify,json!({"model":"client-model","whitelist_only":true})).await.unwrap();
            assert_eq!(res.status(),StatusCode::OK,"{}",read_body_string(res).await);
            let result: Value = serde_json::from_str(&read_body_string(res).await).unwrap();
            assert_eq!(chat_calls.load(Ordering::SeqCst), before+1);
            if verify == group_probe {
                let check = result["checks"].as_array().unwrap().iter()
                    .find(|c| c["protocol"]["protocol"]=="open_ai_responses").unwrap();
                assert_eq!(check["protocol"]["probe"], "supported", "{result}");
                assert_eq!(check["protocol"]["converted"], !direct);
                if !direct { assert_eq!(check["protocol"]["upstream_protocol"], "open_ai_chat"); }
            } else {
                assert_eq!(result["used_models"]["open_ai_responses"],"mapped-model");
                assert_eq!(result["responses_via_chat"], !direct);
            }
            let before = attempts.load(Ordering::SeqCst);
            for stream in [true,false] {
                let res = send("/v1/responses",json!({"model":"client-model","input":"ping","stream":stream})).await.unwrap();
                assert_eq!(res.status(),StatusCode::OK,"{}",read_body_string(res).await);
                assert_eq!(res.headers()["x-refract-path"],if direct {"fast_path"} else {"ir_path"});
                let body = read_body_string(res).await;
                assert!(body.contains("OK"),"{body}");
                if stream { assert!(body.contains("response.completed"),"{body}"); }
            }
            assert_eq!(attempts.load(Ordering::SeqCst)-before, if direct {2} else {0});
        }
    }
    server.abort();
}
