use std::{io::Read, sync::Arc};

use axum::http::{HeaderMap, header};
use bytes::Bytes;
use refract_ir::{CanonicalError, ErrorKind};
use tokio::sync::Semaphore;

pub const MAX_REQUEST_BYTES: usize = 64 * 1024 * 1024;
static DECODERS: std::sync::LazyLock<Arc<Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(Semaphore::new(4)));

pub async fn decode_responses(
    mut headers: HeaderMap,
    body: Bytes,
) -> Result<(HeaderMap, Bytes), CanonicalError> {
    let mut encodings = headers.get_all(header::CONTENT_ENCODING).iter();
    let Some(encoding) = encodings.next() else {
        return Ok((headers, body));
    };
    let encoding = encoding.to_str().unwrap_or_default().trim();
    let single_encoding = encodings.next().is_none();
    if single_encoding && encoding.eq_ignore_ascii_case("identity") {
        return Ok((headers, body));
    }
    if !single_encoding || !encoding.eq_ignore_ascii_case("zstd") {
        return Err(CanonicalError::new(
            ErrorKind::BadRequest,
            415,
            "Responses 请求的 Content-Encoding 仅支持 identity 或 zstd",
        ));
    }

    let permit = Arc::clone(&DECODERS).try_acquire_owned().map_err(|_| {
        CanonicalError::new(ErrorKind::RateLimited, 429, "压缩请求处理繁忙，请稍后重试")
    })?;
    let decoded = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        decode_zstd(&body, MAX_REQUEST_BYTES)
    })
    .await
    .map_err(|_| CanonicalError::new(ErrorKind::Internal, 500, "请求解压任务失败"))??;
    headers.remove(header::CONTENT_ENCODING);
    headers.remove(header::CONTENT_LENGTH);
    Ok((headers, decoded))
}

fn decode_zstd(body: &[u8], limit: usize) -> Result<Bytes, CanonicalError> {
    let invalid = |_| CanonicalError::bad_request("无效或不完整的 zstd 请求体");
    let mut decoder = zstd::stream::read::Decoder::new(body).map_err(invalid)?;
    decoder.window_log_max(26).map_err(invalid)?;
    let mut decoded = Vec::new();
    decoder
        .by_ref()
        .take(limit as u64)
        .read_to_end(&mut decoded)
        .map_err(invalid)?;
    if decoded.len() == limit && decoder.read(&mut [0_u8; 1]).map_err(invalid)? > 0 {
        return Err(CanonicalError::new(
            ErrorKind::BadRequest,
            413,
            "解压后的请求体超过 64 MiB",
        ));
    }
    Ok(Bytes::from(decoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn responses_decode_removes_encoding_and_length() {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_ENCODING, "zstd".parse().unwrap());
        headers.insert(header::CONTENT_LENGTH, "50".parse().unwrap());
        let json = br#"{"model":"gpt-6.2-sol","input":"sample"}"#;
        let body = zstd::bulk::compress(json, 3).unwrap();
        let (headers, decoded) = decode_responses(headers, body.into()).await.unwrap();
        assert!(headers.is_empty());
        assert_eq!(decoded.as_ref(), json);
    }

    #[test]
    fn zstd_enforces_the_decoded_limit_and_rejects_corruption() {
        let encoded = zstd::bulk::compress(&[b'x'; 1024], 3).unwrap();
        assert_eq!(decode_zstd(&encoded, 32).unwrap_err().http_status, 413);
        assert_eq!(
            decode_zstd(&encoded[..encoded.len() - 1], 1024)
                .unwrap_err()
                .http_status,
            400
        );
    }
}
