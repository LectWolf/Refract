use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::Utc;
use md5::{Digest as _, Md5};
use reqwest::Client;
use rsa::{
    RsaPrivateKey, RsaPublicKey,
    pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey},
    pkcs1v15::{Signature, SigningKey, VerifyingKey},
    pkcs8::{DecodePrivateKey, DecodePublicKey},
    signature::{RandomizedSigner, SignatureEncoding, Verifier},
};
use serde_json::Value;
use sha2::Sha256;

use crate::state::PaymentProviderInstance;

#[derive(Debug, Clone)]
pub struct PrecreateOrderResult {
    pub qr_code: Option<String>,
    pub pay_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TradeQueryResult {
    pub trade_status: String,
    pub trade_no: Option<String>,
}

fn decode_pem_or_raw_base64(input: &str) -> Result<Vec<u8>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("密钥不能为空".to_string());
    }
    let body: String = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("-----BEGIN ") && !line.starts_with("-----END "))
        .collect::<Vec<_>>()
        .join("");
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    B64.decode(compact.as_bytes())
        .map_err(|e| format!("密钥 Base64 解码失败: {e}"))
}

fn parse_rsa_private_key(input: &str) -> Result<RsaPrivateKey, String> {
    let der = decode_pem_or_raw_base64(input)?;
    RsaPrivateKey::from_pkcs8_der(&der)
        .or_else(|_| RsaPrivateKey::from_pkcs1_der(&der))
        .map_err(|e| format!("解析应用私钥失败（请确认是 PKCS8 或 PKCS1 RSA 私钥）: {e}"))
}

fn parse_rsa_public_key(input: &str) -> Result<RsaPublicKey, String> {
    let der = decode_pem_or_raw_base64(input)?;
    RsaPublicKey::from_public_key_der(&der)
        .or_else(|_| RsaPublicKey::from_pkcs1_der(&der))
        .map_err(|e| format!("解析支付宝公钥失败: {e}"))
}

/// Canonicalizes Alipay OpenAPI parameters sorted by ASCII key, skipping `sign` & empty strings.
pub fn build_alipay_sign_string(params: &BTreeMap<String, String>) -> String {
    refract_store::build_alipay_sign_content(params)
}

/// Signs content using Alipay RSA2 (SHA256withRSA).
pub fn sign_alipay_rsa2(content: &str, private_key_str: &str) -> Result<String, String> {
    let key = parse_rsa_private_key(private_key_str)?;
    let signing_key = SigningKey::<Sha256>::new(key);
    let mut rng = rand_core_compat::OsRng;
    let sig: Signature = signing_key.sign_with_rng(&mut rng, content.as_bytes());
    Ok(B64.encode(sig.to_bytes()))
}

/// Verifies Alipay RSA2 callback/response signature against `sign_content` & `sign`.
pub fn verify_alipay_rsa2(
    content: &str,
    sign_b64: &str,
    public_key_str: &str,
) -> Result<bool, String> {
    let pub_key = parse_rsa_public_key(public_key_str)?;
    let verifying_key = VerifyingKey::<Sha256>::new(pub_key);
    let raw_sig = B64
        .decode(sign_b64.trim().as_bytes())
        .map_err(|e| format!("签名 Base64 无效: {e}"))?;
    let sig = Signature::try_from(raw_sig.as_slice())
        .map_err(|e| format!("签名格式无效: {e}"))?;
    Ok(verifying_key.verify(content.as_bytes(), &sig).is_ok())
}

/// Verifies Alipay async notification form payload (`sign_type=RSA2`).
pub fn verify_alipay_notify_params(
    params: &BTreeMap<String, String>,
    public_key_str: &str,
) -> Result<bool, String> {
    let Some(sign) = params.get("sign").filter(|s| !s.trim().is_empty()) else {
        return Err("回调缺少 sign 参数".to_string());
    };
    let mut filtered = BTreeMap::new();
    for (k, v) in params {
        if k != "sign" && k != "sign_type" && !v.trim().is_empty() {
            filtered.insert(k.clone(), v.clone());
        }
    }
    let content = build_alipay_sign_string(&filtered);
    verify_alipay_rsa2(&content, sign, public_key_str)
}

fn alipay_gateway_url(sandbox: bool) -> &'static str {
    if sandbox {
        "https://openapi-sandbox.dl.alipaydev.com/gateway.do?charset=utf-8"
    } else {
        "https://openapi.alipay.com/gateway.do?charset=utf-8"
    }
}

fn decode_alipay_response_json(bytes: &[u8]) -> Result<Value, String> {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => std::borrow::Cow::Borrowed(s),
        Err(_) => encoding_rs::GB18030.decode(bytes).0,
    };
    serde_json::from_str::<Value>(text.as_ref()).map_err(|e| {
        let snippet: String = text
            .chars()
            .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
            .take(240)
            .collect();
        format!("{e} (响应内容: {snippet})")
    })
}

async fn call_alipay_openapi(
    client: &Client,
    provider: &PaymentProviderInstance,
    method: &str,
    notify_url: Option<&str>,
    biz_content: Value,
) -> Result<Value, String> {
    if provider.app_id.trim().is_empty() || provider.private_key.trim().is_empty() {
        return Err("支付宝实例缺少 APPID 或应用私钥，请先在系统设置 → 支付设置中完善配置".to_string());
    }
    let mut params = BTreeMap::new();
    params.insert("app_id".to_string(), provider.app_id.trim().to_string());
    params.insert("method".to_string(), method.to_string());
    params.insert("format".to_string(), "JSON".to_string());
    params.insert("charset".to_string(), "utf-8".to_string());
    params.insert("sign_type".to_string(), "RSA2".to_string());
    params.insert(
        "timestamp".to_string(),
        Utc::now()
            .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).expect("UTC+8"))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
    );
    params.insert("version".to_string(), "1.0".to_string());
    if let Some(nu) = notify_url.filter(|s| !s.trim().is_empty()) {
        params.insert("notify_url".to_string(), nu.trim().to_string());
    }
    params.insert("biz_content".to_string(), biz_content.to_string());

    let sign_content = build_alipay_sign_string(&params);
    let sign = sign_alipay_rsa2(&sign_content, &provider.private_key)?;
    params.insert("sign".to_string(), sign);

    let gateway = alipay_gateway_url(provider.sandbox);
    let resp = client
        .post(gateway)
        .header("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")
        .form(&params)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("请求支付宝网关失败: {e}"))?;
    let status = resp.status();
    let raw_bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取支付宝响应失败 (HTTP {status}): {e}"))?;
    let json_val = decode_alipay_response_json(&raw_bytes)
        .map_err(|e| format!("解析支付宝响应失败 (HTTP {status}): {e}"))?;
    let resp_key = format!("{}_response", method.replace('.', "_"));
    let inner = json_val
        .get(&resp_key)
        .or_else(|| json_val.get("error_response"))
        .cloned()
        .ok_or_else(|| format!("支付宝响应缺少 {resp_key}: {json_val}"))?;
    let code = inner.get("code").and_then(Value::as_str).unwrap_or_default();
    if code != "10000" {
        let sub_msg = inner
            .get("sub_msg")
            .or_else(|| inner.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("未知网关错误");
        let sub_code = inner
            .get("sub_code")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        return match sub_code {
            Some(sc) => Err(format!("支付宝网关拒绝 ({code} / {sc}): {sub_msg}")),
            None => Err(format!("支付宝网关拒绝 ({code}): {sub_msg}")),
        };
    }
    Ok(inner)
}

pub async fn alipay_trade_precreate(
    client: &Client,
    provider: &PaymentProviderInstance,
    notify_url: &str,
    out_trade_no: &str,
    subject: &str,
    amount_cny: &str,
) -> Result<PrecreateOrderResult, String> {
    let biz = serde_json::json!({
        "out_trade_no": out_trade_no,
        "total_amount": amount_cny,
        "subject": subject,
    });
    let inner = call_alipay_openapi(
        client,
        provider,
        "alipay.trade.precreate",
        Some(notify_url),
        biz,
    )
    .await?;
    let qr_code = inner
        .get("qr_code")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(PrecreateOrderResult {
        qr_code: qr_code.clone(),
        pay_url: qr_code,
    })
}

pub async fn alipay_trade_query(
    client: &Client,
    provider: &PaymentProviderInstance,
    out_trade_no: &str,
) -> Result<TradeQueryResult, String> {
    let biz = serde_json::json!({
        "out_trade_no": out_trade_no,
    });
    let inner = call_alipay_openapi(client, provider, "alipay.trade.query", None, biz).await?;
    Ok(TradeQueryResult {
        trade_status: inner
            .get("trade_status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        trade_no: inner
            .get("trade_no")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

pub async fn alipay_trade_refund(
    client: &Client,
    provider: &PaymentProviderInstance,
    out_trade_no: &str,
    trade_no: Option<&str>,
    refund_amount_cny: &str,
    reason: &str,
    out_request_no: &str,
) -> Result<(), String> {
    let mut biz = serde_json::Map::new();
    biz.insert("out_trade_no".to_string(), Value::String(out_trade_no.to_string()));
    if let Some(tn) = trade_no.filter(|s| !s.trim().is_empty()) {
        biz.insert("trade_no".to_string(), Value::String(tn.to_string()));
    }
    biz.insert(
        "refund_amount".to_string(),
        Value::String(refund_amount_cny.to_string()),
    );
    biz.insert("refund_reason".to_string(), Value::String(reason.to_string()));
    biz.insert(
        "out_request_no".to_string(),
        Value::String(out_request_no.to_string()),
    );
    let inner = call_alipay_openapi(
        client,
        provider,
        "alipay.trade.refund",
        None,
        Value::Object(biz),
    )
    .await?;
    let fund_change = inner
        .get("fund_change")
        .and_then(Value::as_str)
        .unwrap_or("Y");
    if fund_change == "N" {
        return Ok(());
    }
    Ok(())
}

/// Computes Epay (易支付) MD5 signature: sorted non-empty params (excluding sign & sign_type) + merchant_key.
pub fn sign_epay_md5(params: &BTreeMap<String, String>, merchant_key: &str) -> String {
    let mut sign_str = params
        .iter()
        .filter(|(k, v)| k.as_str() != "sign" && k.as_str() != "sign_type" && !v.trim().is_empty())
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    sign_str.push_str(merchant_key.trim());
    let mut hasher = Md5::new();
    hasher.update(sign_str.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn verify_epay_md5(params: &BTreeMap<String, String>, merchant_key: &str) -> bool {
    let Some(given) = params.get("sign").map(|s| s.trim().to_ascii_lowercase()) else {
        return false;
    };
    !given.is_empty() && sign_epay_md5(params, merchant_key) == given
}

/// Parameters for creating an Epay order.
pub struct EpayOrderRequest<'a> {
    pub notify_url: &'a str,
    pub return_url: &'a str,
    pub out_trade_no: &'a str,
    pub subject: &'a str,
    pub amount_cny: &'a str,
    pub pay_type: &'a str,
}

pub async fn epay_create_order(
    client: &Client,
    provider: &PaymentProviderInstance,
    req: &EpayOrderRequest<'_>,
) -> Result<PrecreateOrderResult, String> {
    if provider.endpoint_url.trim().is_empty()
        || provider.merchant_id.trim().is_empty()
        || provider.merchant_key.trim().is_empty()
    {
        return Err("易支付实例缺少网关地址、商户 ID 或商户密钥".to_string());
    }
    let mut params = BTreeMap::new();
    params.insert("pid".to_string(), provider.merchant_id.trim().to_string());
    params.insert("type".to_string(), req.pay_type.to_string());
    params.insert("out_trade_no".to_string(), req.out_trade_no.to_string());
    params.insert("notify_url".to_string(), req.notify_url.to_string());
    params.insert("return_url".to_string(), req.return_url.to_string());
    params.insert("name".to_string(), req.subject.to_string());
    params.insert("money".to_string(), req.amount_cny.to_string());
    let sign = sign_epay_md5(&params, &provider.merchant_key);
    params.insert("sign".to_string(), sign);
    params.insert("sign_type".to_string(), "MD5".to_string());

    let url = format!("{}/mapi.php", provider.endpoint_url.trim().trim_end_matches('/'));
    let resp = client
        .post(&url)
        .form(&params)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("请求易支付网关失败: {e}"))?;
    let json_val: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析易支付响应失败: {e}"))?;
    let code = json_val.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 1 {
        let msg = json_val
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("易支付下单失败");
        return Err(msg.to_string());
    }
    let qr_code = json_val
        .get("qrcode")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let pay_url = json_val
        .get("payurl")
        .or_else(|| json_val.get("urlscheme"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| qr_code.clone());
    Ok(PrecreateOrderResult { qr_code, pay_url })
}

mod rand_core_compat {
    use rsa::rand_core::{CryptoRng, Error, RngCore};

    #[derive(Default)]
    pub struct OsRng;

    impl RngCore for OsRng {
        fn next_u32(&mut self) -> u32 {
            let mut b = [0u8; 4];
            self.fill_bytes(&mut b);
            u32::from_le_bytes(b)
        }

        fn next_u64(&mut self) -> u64 {
            let mut b = [0u8; 8];
            self.fill_bytes(&mut b);
            u64::from_le_bytes(b)
        }

        fn fill_bytes(&mut self, dest: &mut [u8]) {
            let _ = self.try_fill_bytes(dest);
        }

        fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Error> {
            getrandom::getrandom(dest).map_err(|e| {
                let code = std::num::NonZeroU32::new(e.raw_os_error().unwrap_or(1) as u32)
                    .unwrap_or(std::num::NonZeroU32::MIN);
                Error::from(code)
            })
        }
    }

    impl CryptoRng for OsRng {}
}

#[cfg(test)]
mod tests {
    use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey};

    use super::*;

    #[test]
    fn alipay_rsa2_sign_and_verify_roundtrip_and_epay_md5_work() {
        let mut rng = rand_core_compat::OsRng;
        let priv_key = RsaPrivateKey::new(&mut rng, 2048).unwrap();
        let pub_key = priv_key.to_public_key();
        let priv_pem = priv_key
            .to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
            .unwrap()
            .to_string();
        let pub_pem = pub_key
            .to_public_key_pem(rsa::pkcs8::LineEnding::LF)
            .unwrap();

        let mut params = BTreeMap::new();
        params.insert("out_trade_no".to_string(), "PAY20261208001".to_string());
        params.insert("trade_no".to_string(), "20261208220014001".to_string());
        params.insert("trade_status".to_string(), "TRADE_SUCCESS".to_string());
        params.insert("total_amount".to_string(), "50.00".to_string());

        let content = build_alipay_sign_string(&params);
        let sign = sign_alipay_rsa2(&content, &priv_pem).unwrap();
        params.insert("sign".to_string(), sign);
        params.insert("sign_type".to_string(), "RSA2".to_string());

        assert!(verify_alipay_notify_params(&params, &pub_pem).unwrap());

        let mut tampered = params.clone();
        tampered.insert("total_amount".to_string(), "500.00".to_string());
        assert!(!verify_alipay_notify_params(&tampered, &pub_pem).unwrap());

        let mut ep = BTreeMap::new();
        ep.insert("pid".to_string(), "1001".to_string());
        ep.insert("out_trade_no".to_string(), "ORD123".to_string());
        ep.insert("money".to_string(), "10.00".to_string());
        ep.insert("sign".to_string(), sign_epay_md5(&ep, "secret_k"));
        assert!(verify_epay_md5(&ep, "secret_k"));
        assert!(!verify_epay_md5(&ep, "wrong_k"));
    }

    #[test]
    fn alipay_response_decoder_handles_utf8_and_gbk_bytes() {
        let utf8_json = br#"{"alipay_trade_precreate_response":{"code":"10000","msg":"Success","qr_code":"https://qr.alipay.com/bax001"}}"#;
        let v1 = decode_alipay_response_json(utf8_json).unwrap();
        assert_eq!(
            v1["alipay_trade_precreate_response"]["code"].as_str(),
            Some("10000")
        );

        let gbk_str = r#"{"error_response":{"code":"40002","msg":"无效的参数","sub_code":"isv.invalid-signature","sub_msg":"验签出错"}}"#;
        let (gbk_bytes, _, _) = encoding_rs::GB18030.encode(gbk_str);
        let v2 = decode_alipay_response_json(&gbk_bytes).unwrap();
        assert_eq!(v2["error_response"]["sub_msg"].as_str(), Some("验签出错"));
    }
}
