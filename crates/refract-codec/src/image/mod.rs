use bytes::Bytes;
use refract_ir::{
    CanonicalError, CanonicalImageRequest, CanonicalImageResponse, GeneratedImage,
    ImageBillingDetail, ImageOperation, ImageResponseFormat, MediaSource, NormalizedUsage,
    Protocol,
};
use serde_json::{Map, Value, json};

use crate::{
    EncodedRequest, ImageCodec,
    common::{parse_image_url_source, parse_json_error_payload, to_json_bytes},
    gemini::decode_gemini_usage,
    openai_chat::collect_extra,
};

/// Codec for OpenAI / GPT Image generation & edit endpoints (`/v1/images/generations`, `/v1/images/edits`).
#[derive(Debug, Default, Clone, Copy)]
pub struct OpenAiImageCodec;

impl ImageCodec for OpenAiImageCodec {
    fn protocol(&self) -> Protocol {
        Protocol::OpenAiImage
    }

    fn decode_image_request(&self, raw: &[u8]) -> Result<CanonicalImageRequest, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::bad_request(format!("invalid image JSON body: {e}")))?;
        let obj = root
            .as_object()
            .ok_or_else(|| CanonicalError::bad_request("request body must be a JSON object"))?;

        let model = obj
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("gpt-image-1")
            .to_string();
        let prompt = obj
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or_else(|| CanonicalError::bad_request("image request missing 'prompt'"))?
            .to_string();

        let mut input_images = Vec::new();
        if let Some(img) = obj.get("image") {
            match img {
                Value::String(s) => input_images.push(parse_image_url_source(s)),
                Value::Array(arr) => {
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            input_images.push(parse_image_url_source(s));
                        }
                    }
                }
                _ => {}
            }
        }
        let mask = obj
            .get("mask")
            .and_then(Value::as_str)
            .map(parse_image_url_source);

        let operation = if !input_images.is_empty() || mask.is_some() {
            ImageOperation::Edit
        } else {
            ImageOperation::Generate
        };

        let response_format = obj
            .get("response_format")
            .and_then(Value::as_str)
            .and_then(|s| match s {
                "b64_json" => Some(ImageResponseFormat::B64Json),
                "url" => Some(ImageResponseFormat::Url),
                _ => None,
            });

        let extra = collect_extra(obj, KNOWN_OPENAI_IMAGE_KEYS);

        Ok(CanonicalImageRequest {
            model,
            operation,
            prompt,
            n: obj.get("n").and_then(Value::as_u64).map(|v| v as u32),
            size: obj.get("size").and_then(Value::as_str).map(str::to_string),
            quality: obj
                .get("quality")
                .and_then(Value::as_str)
                .map(str::to_string),
            background: obj
                .get("background")
                .and_then(Value::as_str)
                .map(str::to_string),
            output_format: obj
                .get("output_format")
                .and_then(Value::as_str)
                .map(str::to_string),
            response_format,
            input_images,
            mask,
            extra,
        })
    }

    fn encode_image_request(
        &self,
        req: &CanonicalImageRequest,
    ) -> Result<EncodedRequest, CanonicalError> {
        let mut root = Map::new();
        root.insert("model".to_string(), json!(req.model));
        root.insert("prompt".to_string(), json!(req.prompt));
        if let Some(n) = req.n {
            root.insert("n".to_string(), json!(n));
        }
        if let Some(size) = &req.size {
            root.insert("size".to_string(), json!(size));
        }
        if let Some(quality) = &req.quality {
            root.insert("quality".to_string(), json!(quality));
        }
        if let Some(bg) = &req.background {
            root.insert("background".to_string(), json!(bg));
        }
        if let Some(fmt) = &req.output_format {
            root.insert("output_format".to_string(), json!(fmt));
        }
        if let Some(rf) = req.response_format {
            let rf_str = match rf {
                ImageResponseFormat::B64Json => "b64_json",
                ImageResponseFormat::Url => "url",
            };
            root.insert("response_format".to_string(), json!(rf_str));
        }
        for (k, v) in &req.extra {
            root.insert(k.clone(), v.clone());
        }

        let path_suffix = match req.operation {
            ImageOperation::Generate => "/v1/images/generations",
            ImageOperation::Edit => "/v1/images/edits",
        };

        Ok(EncodedRequest {
            body: to_json_bytes(&Value::Object(root))?,
            path_suffix: Some(path_suffix.to_string()),
            extra_headers: Vec::new(),
            warnings: Vec::new(),
        })
    }

    fn decode_image_response(&self, raw: &[u8]) -> Result<CanonicalImageResponse, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::codec(format!("invalid OpenAI image response: {e}")))?;
        if let Some(err) = parse_json_error_payload(&root) {
            return Err(err);
        }

        let created = root.get("created").and_then(Value::as_i64).unwrap_or(0);
        let data_arr = root
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| CanonicalError::codec("OpenAI image response missing 'data' array"))?;

        let mut images = Vec::with_capacity(data_arr.len());
        for item in data_arr {
            images.push(GeneratedImage {
                b64_json: item
                    .get("b64_json")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                url: item.get("url").and_then(Value::as_str).map(str::to_string),
                revised_prompt: item
                    .get("revised_prompt")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                mime_type: None,
            });
        }

        let size = root.get("size").and_then(Value::as_str).map(str::to_string);
        let quality = root
            .get("quality")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut usage = NormalizedUsage::from_image(images.len() as u32, size, quality);

        if let Some(u) = root.get("usage").and_then(Value::as_object) {
            let input_tokens = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
            let output_tokens = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
            usage.uncached_input_tokens = input_tokens;
            usage.output_tokens = output_tokens;
            usage.output_includes_reasoning = true;
        }

        Ok(CanonicalImageResponse {
            created,
            images,
            usage,
        })
    }

    fn encode_image_response(&self, resp: &CanonicalImageResponse) -> Result<Bytes, CanonicalError> {
        let data: Vec<Value> = resp
            .images
            .iter()
            .map(|img| {
                let mut obj = Map::new();
                if let Some(b64) = &img.b64_json {
                    obj.insert("b64_json".to_string(), json!(b64));
                }
                if let Some(url) = &img.url {
                    obj.insert("url".to_string(), json!(url));
                }
                if let Some(rp) = &img.revised_prompt {
                    obj.insert("revised_prompt".to_string(), json!(rp));
                }
                Value::Object(obj)
            })
            .collect();

        let mut root = Map::new();
        root.insert("created".to_string(), json!(resp.created));
        root.insert("data".to_string(), Value::Array(data));
        if resp.usage.uncached_input_tokens > 0 || resp.usage.output_tokens > 0 {
            root.insert(
                "usage".to_string(),
                json!({
                    "input_tokens": resp.usage.uncached_input_tokens,
                    "output_tokens": resp.usage.output_tokens,
                    "total_tokens": resp.usage.uncached_input_tokens + resp.usage.output_tokens,
                }),
            );
        }
        to_json_bytes(&Value::Object(root))
    }
}

/// Codec for Google Gemini native image generation/editing (`generateContent` with `IMAGE` modality).
#[derive(Debug, Default, Clone, Copy)]
pub struct GeminiImageCodec;

impl ImageCodec for GeminiImageCodec {
    fn protocol(&self) -> Protocol {
        Protocol::GeminiImage
    }

    fn decode_image_request(&self, raw: &[u8]) -> Result<CanonicalImageRequest, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::bad_request(format!("invalid Gemini image JSON: {e}")))?;
        let obj = root
            .as_object()
            .ok_or_else(|| CanonicalError::bad_request("request body must be a JSON object"))?;

        let model = obj
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("gemini-2.5-flash-image")
            .to_string();

        let mut prompts = Vec::new();
        let mut input_images = Vec::new();
        if let Some(contents) = obj.get("contents").and_then(Value::as_array) {
            for turn in contents {
                if let Some(parts) = turn.get("parts").and_then(Value::as_array) {
                    for p in parts {
                        if let Some(t) = p.get("text").and_then(Value::as_str) {
                            prompts.push(t);
                        }
                        if let Some(inline) = p.get("inlineData").or_else(|| p.get("inline_data")) {
                            let mime = inline
                                .get("mimeType")
                                .or_else(|| inline.get("mime_type"))
                                .and_then(Value::as_str)
                                .unwrap_or("image/png")
                                .to_string();
                            let data = inline
                                .get("data")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            input_images.push(MediaSource::Base64 {
                                media_type: mime,
                                data,
                            });
                        }
                    }
                }
            }
        }

        let img_cfg = obj
            .get("generationConfig")
            .or_else(|| obj.get("generation_config"))
            .and_then(|g| g.get("imageConfig").or_else(|| g.get("image_config")));
        let size = img_cfg
            .and_then(|ic| ic.get("aspectRatio"))
            .and_then(Value::as_str)
            .map(aspect_ratio_to_size);

        let operation = if input_images.is_empty() {
            ImageOperation::Generate
        } else {
            ImageOperation::Edit
        };

        Ok(CanonicalImageRequest {
            model,
            operation,
            prompt: prompts.join("\n"),
            n: None,
            size,
            quality: None,
            background: None,
            output_format: None,
            response_format: Some(ImageResponseFormat::B64Json),
            input_images,
            mask: None,
            extra: Map::new(),
        })
    }

    fn encode_image_request(
        &self,
        req: &CanonicalImageRequest,
    ) -> Result<EncodedRequest, CanonicalError> {
        let mut parts = vec![json!({ "text": req.prompt })];
        for src in &req.input_images {
            if let MediaSource::Base64 { media_type, data } = src {
                parts.push(json!({
                    "inlineData": {
                        "mimeType": media_type,
                        "data": data,
                    }
                }));
            }
        }

        let mut gen_cfg = Map::new();
        gen_cfg.insert("responseModalities".to_string(), json!(["TEXT", "IMAGE"]));
        if let Some(size) = &req.size
            && let Some(ar) = size_to_aspect_ratio(size)
        {
            gen_cfg.insert("imageConfig".to_string(), json!({ "aspectRatio": ar }));
        }

        let body = json!({
            "contents": [{ "role": "user", "parts": parts }],
            "generationConfig": Value::Object(gen_cfg),
        });

        Ok(EncodedRequest {
            body: to_json_bytes(&body)?,
            path_suffix: Some(format!("/v1beta/models/{}:generateContent", req.model)),
            extra_headers: Vec::new(),
            warnings: Vec::new(),
        })
    }

    fn decode_image_response(&self, raw: &[u8]) -> Result<CanonicalImageResponse, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::codec(format!("invalid Gemini image response: {e}")))?;
        if let Some(err) = parse_json_error_payload(&root) {
            return Err(err);
        }

        let mut images = Vec::new();
        let mut revised_text = Vec::new();

        if let Some(cands) = root.get("candidates").and_then(Value::as_array) {
            for cand in cands {
                if let Some(parts) = cand
                    .get("content")
                    .and_then(|c| c.get("parts"))
                    .and_then(Value::as_array)
                {
                    for p in parts {
                        if let Some(t) = p.get("text").and_then(Value::as_str) {
                            revised_text.push(t.to_string());
                        }
                        if let Some(inline) = p.get("inlineData").or_else(|| p.get("inline_data"))
                        {
                            let mime_type = inline
                                .get("mimeType")
                                .or_else(|| inline.get("mime_type"))
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            let b64_json = inline
                                .get("data")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            if b64_json.is_some() {
                                images.push(GeneratedImage {
                                    b64_json,
                                    url: None,
                                    revised_prompt: if revised_text.is_empty() {
                                        None
                                    } else {
                                        Some(revised_text.join("\n"))
                                    },
                                    mime_type,
                                });
                            }
                        }
                    }
                }
            }
        }

        if images.is_empty() && gemini_image_safety_blocked(&root) {
            return Err(CanonicalError::bad_request(
                "Your request did not pass content safety review. Please adjust your prompt or input files and try again.",
            )
            .with_upstream_meta(Some("content_policy_violation".to_string()), None, None));
        }

        let mut usage = root
            .get("usageMetadata")
            .map(decode_gemini_usage)
            .unwrap_or_default();
        let count = images.len() as u32;
        usage.image_count = count;
        usage.image_billing = Some(ImageBillingDetail {
            size: None,
            quality: None,
            count,
            reference_image_count: 0,
        });

        Ok(CanonicalImageResponse {
            created: 0,
            images,
            usage,
        })
    }

    fn encode_image_response(&self, resp: &CanonicalImageResponse) -> Result<Bytes, CanonicalError> {
        let mut parts = Vec::new();
        for img in &resp.images {
            if let Some(b64) = &img.b64_json {
                parts.push(json!({
                    "inlineData": {
                        "mimeType": img.mime_type.as_deref().unwrap_or("image/png"),
                        "data": b64,
                    }
                }));
            }
        }

        let payload = json!({
            "candidates": [{
                "index": 0,
                "content": {
                    "role": "model",
                    "parts": parts,
                },
                "finishReason": "STOP",
            }]
        });
        to_json_bytes(&payload)
    }
}

fn gemini_image_safety_blocked(root: &Value) -> bool {
    let is_safety_block = |reason: &str| {
        matches!(
            reason,
            "SAFETY" | "IMAGE_SAFETY" | "PROHIBITED_CONTENT" | "IMAGE_PROHIBITED_CONTENT"
        )
    };
    root.pointer("/promptFeedback/blockReason")
        .or_else(|| root.pointer("/prompt_feedback/block_reason"))
        .and_then(Value::as_str)
        .is_some_and(is_safety_block)
        || root.get("candidates").and_then(Value::as_array).is_some_and(|candidates| {
            candidates.iter().any(|candidate| {
                candidate.get("finishReason").or_else(|| candidate.get("finish_reason"))
                    .and_then(Value::as_str)
                    .is_some_and(is_safety_block)
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_image_safety_blocks_are_request_errors() {
        for body in [
            br#"{"promptFeedback":{"blockReason":"PROHIBITED_CONTENT"}}"#.as_slice(),
            br#"{"candidates":[{"finishReason":"IMAGE_SAFETY"}]}"#,
        ] {
            let error = GeminiImageCodec.decode_image_response(body).unwrap_err();
            assert_eq!(error.http_status, 400);
            assert_eq!(error.upstream_code.as_deref(), Some("content_policy_violation"));
        }
    }
}

const KNOWN_OPENAI_IMAGE_KEYS: &[&str] = &[
    "model",
    "prompt",
    "n",
    "size",
    "quality",
    "background",
    "output_format",
    "response_format",
    "image",
    "mask",
];

fn size_to_aspect_ratio(size: &str) -> Option<&'static str> {
    match size {
        "1024x1024" => Some("1:1"),
        "1536x1024" => Some("3:2"),
        "1024x1536" => Some("2:3"),
        "1792x1024" => Some("16:9"),
        "1024x1792" => Some("9:16"),
        _ => None,
    }
}

fn aspect_ratio_to_size(ar: &str) -> String {
    match ar {
        "1:1" => "1024x1024".to_string(),
        "3:2" => "1536x1024".to_string(),
        "2:3" => "1024x1536".to_string(),
        "16:9" => "1792x1024".to_string(),
        "9:16" => "1024x1792".to_string(),
        other => other.to_string(),
    }
}
