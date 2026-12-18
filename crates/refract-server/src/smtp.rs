use std::{collections::BTreeMap, sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::TlsConnector;

use crate::state::{EmailTemplateConfig, SmtpSettings};
use refract_store::NANO_PER_CNY;

/// Default responsive HTML verification email template supporting `{{site_name}}`,
/// `{{code}}`, `{{expires_minutes}}`, and `{{contact_text}}` placeholders.
pub fn default_verify_email_html_template() -> String {
    r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>{{site_name}} 邮箱验证</title>
</head>
<body style="margin:0;padding:0;background-color:#09090b;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,'PingFang SC','Microsoft YaHei',sans-serif;color:#e4e4e7;">
  <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background:radial-gradient(circle at top,#064e3b 0%,#09090b 62%);padding:20px 14px;">
    <tr>
      <td align="center">
        <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="max-width:500px;background-color:#111114;border:1px solid #27272a;border-radius:16px;overflow:hidden;box-shadow:0 16px 40px rgba(0,0,0,0.45);">
          <tr>
            <td style="padding:20px 24px 16px;border-bottom:1px solid #27272a;">
              <div style="display:inline-block;padding:3px 10px;border-radius:999px;background-color:rgba(16,185,129,0.14);border:1px solid rgba(16,185,129,0.35);color:#34d399;font-size:11px;font-weight:600;letter-spacing:0.06em;">
                IDENTITY VERIFICATION
              </div>
              <h1 style="margin:10px 0 4px;font-size:18px;font-weight:700;color:#ffffff;letter-spacing:-0.01em;">
                {{site_name}} 注册安全验证
              </h1>
              <p style="margin:0;font-size:13px;line-height:1.55;color:#a1a1aa;">
                您正在使用该邮箱完成账号验证，请复制下方一次性数字验证码继续操作：
              </p>
            </td>
          </tr>
          <tr>
            <td style="padding:20px 24px;text-align:center;">
              <div style="display:inline-block;padding:12px 24px;border-radius:12px;background:linear-gradient(135deg,rgba(16,185,129,0.16),rgba(6,182,212,0.12));border:1px solid rgba(16,185,129,0.4);">
                <span style="font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:28px;font-weight:800;letter-spacing:0.26em;color:#ffffff;">
                  {{code}}
                </span>
              </div>
              <p style="margin:12px 0 0;font-size:12px;color:#a1a1aa;">
                验证码有效期为 <strong style="color:#34d399;">{{expires_minutes}} 分钟</strong>，请勿向他人泄露。
              </p>
            </td>
          </tr>
          <tr>
            <td style="padding:14px 24px 18px;background-color:#0d0d10;border-top:1px solid #27272a;font-size:11px;line-height:1.55;color:#71717a;">
              <p style="margin:0;">如果这不是您本人的操作，请直接忽略此邮件。</p>
              <p style="margin:4px 0 0;color:#a1a1aa;">{{contact_text}}</p>
            </td>
          </tr>
        </table>
      </td>
    </tr>
  </table>
</body>
</html>"##
        .to_string()
}

pub fn default_password_reset_html_template() -> String {
    r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>{{site_name}} 密码重置</title>
</head>
<body style="margin:0;padding:0;background-color:#09090b;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,'PingFang SC','Microsoft YaHei',sans-serif;color:#e4e4e7;">
  <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background:radial-gradient(circle at top,#1e3a8a 0%,#09090b 62%);padding:20px 14px;">
    <tr>
      <td align="center">
        <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="max-width:500px;background-color:#111114;border:1px solid #27272a;border-radius:16px;overflow:hidden;box-shadow:0 16px 40px rgba(0,0,0,0.45);">
          <tr>
            <td style="padding:20px 24px 16px;border-bottom:1px solid #27272a;">
              <div style="display:inline-block;padding:3px 10px;border-radius:999px;background-color:rgba(59,130,246,0.16);border:1px solid rgba(59,130,246,0.38);color:#60a5fa;font-size:11px;font-weight:600;letter-spacing:0.06em;">
                PASSWORD RESET
              </div>
              <h1 style="margin:10px 0 4px;font-size:18px;font-weight:700;color:#ffffff;">
                {{site_name}} 找回密码验证
              </h1>
              <p style="margin:0;font-size:13px;line-height:1.55;color:#a1a1aa;">
                你好 <strong style="color:#e4e4e7;">{{username}}</strong>，我们收到了您的密码重置请求，请使用以下验证码完成身份校验：
              </p>
            </td>
          </tr>
          <tr>
            <td style="padding:20px 24px;text-align:center;">
              <div style="display:inline-block;padding:12px 24px;border-radius:12px;background:linear-gradient(135deg,rgba(59,130,246,0.16),rgba(14,165,233,0.12));border:1px solid rgba(59,130,246,0.4);">
                <span style="font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:28px;font-weight:800;letter-spacing:0.26em;color:#ffffff;">
                  {{code}}
                </span>
              </div>
              <p style="margin:12px 0 0;font-size:12px;color:#a1a1aa;">
                验证码有效期 <strong style="color:#60a5fa;">{{expires_minutes}} 分钟</strong>。若非本人操作请尽快修改登录密码。
              </p>
            </td>
          </tr>
          <tr>
            <td style="padding:14px 24px 18px;background-color:#0d0d10;border-top:1px solid #27272a;font-size:11px;line-height:1.55;color:#71717a;">
              <p style="margin:0;">该邮件由系统自动发送，请勿直接回复。</p>
              <p style="margin:4px 0 0;color:#a1a1aa;">{{contact_text}}</p>
            </td>
          </tr>
        </table>
      </td>
    </tr>
  </table>
</body>
</html>"##
        .to_string()
}

pub fn default_recharge_success_html_template() -> String {
    billing_email_html(
        "充值到账通知",
        "BILLING RECEIPT",
        "充值已成功到账",
        r#"你好 <strong style="color:#e4e4e7;">{{username}}</strong>，您的账号已完成入账，明细如下："#,
        &[
            ("充值金额", "+¥{{amount}}"),
            ("当前可用余额", "¥{{balance}}"),
            ("充值方式", "{{method}}"),
            ("流水凭证", "{{order_no}}"),
            ("到账时间", "{{time}}"),
        ],
        "感谢使用 {{site_name}}，如有疑问请随时联系管理员。",
    )
}

fn billing_email_html(
    title: &str,
    badge: &str,
    heading: &str,
    intro: &str,
    rows: &[(&str, &str)],
    footer: &str,
) -> String {
    let rows = rows.iter().enumerate().map(|(index, (label, value))| {
        let (border, font, color) = if index == 0 {
            ("", "font-size:17px;font-weight:700;", "#34d399")
        } else {
            ("border-top:1px solid #27272a;", "font-size:13px;", "#e4e4e7")
        };
        format!(r##"<tr>
          <td style="padding:10px 14px;{border}font-size:12px;color:#a1a1aa;">{label}</td>
          <td align="right" style="padding:10px 14px;{border}{font}font-family:ui-monospace,Menlo,monospace;color:{color};">{value}</td>
        </tr>"##)
    }).collect::<String>();
    r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>{{site_name}} {{billing_title}}</title>
</head>
<body style="margin:0;padding:0;background-color:#09090b;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,'PingFang SC','Microsoft YaHei',sans-serif;color:#e4e4e7;">
  <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background:radial-gradient(circle at top,#065f46 0%,#09090b 62%);padding:20px 14px;">
    <tr>
      <td align="center">
        <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="max-width:500px;background-color:#111114;border:1px solid #27272a;border-radius:16px;overflow:hidden;box-shadow:0 16px 40px rgba(0,0,0,0.45);">
          <tr>
            <td style="padding:20px 24px 16px;border-bottom:1px solid #27272a;">
              <div style="display:inline-block;padding:3px 10px;border-radius:999px;background-color:rgba(16,185,129,0.14);border:1px solid rgba(16,185,129,0.35);color:#34d399;font-size:11px;font-weight:600;letter-spacing:0.06em;">
                {{billing_badge}}
              </div>
              <h1 style="margin:10px 0 4px;font-size:18px;font-weight:700;color:#ffffff;">
                {{site_name}} {{billing_heading}}
              </h1>
              <p style="margin:0;font-size:13px;line-height:1.55;color:#a1a1aa;">
                {{billing_intro}}
              </p>
            </td>
          </tr>
          <tr>
            <td style="padding:18px 24px;">
              <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background-color:#18181b;border:1px solid #27272a;border-radius:12px;">
                {{billing_rows}}
              </table>
            </td>
          </tr>
          <tr>
            <td style="padding:14px 24px 18px;background-color:#0d0d10;border-top:1px solid #27272a;font-size:11px;line-height:1.55;color:#71717a;">
              <p style="margin:0;">{{billing_footer}}</p>
              <p style="margin:4px 0 0;color:#a1a1aa;">{{contact_text}}</p>
            </td>
          </tr>
        </table>
      </td>
    </tr>
  </table>
</body>
</html>"##
        .replace("{{billing_title}}", title)
        .replace("{{billing_badge}}", badge)
        .replace("{{billing_heading}}", heading)
        .replace("{{billing_intro}}", intro)
        .replace("{{billing_rows}}", &rows)
        .replace("{{billing_footer}}", footer)
}

pub fn default_login_alert_html_template() -> String {
    r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>{{site_name}} 安全提醒</title>
</head>
<body style="margin:0;padding:0;background-color:#09090b;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,'PingFang SC','Microsoft YaHei',sans-serif;color:#e4e4e7;">
  <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background:radial-gradient(circle at top,#7c2d12 0%,#09090b 62%);padding:20px 14px;">
    <tr>
      <td align="center">
        <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="max-width:500px;background-color:#111114;border:1px solid #27272a;border-radius:16px;overflow:hidden;box-shadow:0 16px 40px rgba(0,0,0,0.45);">
          <tr>
            <td style="padding:20px 24px 16px;border-bottom:1px solid #27272a;">
              <div style="display:inline-block;padding:3px 10px;border-radius:999px;background-color:rgba(245,158,11,0.16);border:1px solid rgba(245,158,11,0.38);color:#fbbf24;font-size:11px;font-weight:600;letter-spacing:0.06em;">
                SECURITY ALERT
              </div>
              <h1 style="margin:10px 0 4px;font-size:18px;font-weight:700;color:#ffffff;">
                {{site_name}} 账号安全通知
              </h1>
              <p style="margin:0;font-size:13px;line-height:1.55;color:#a1a1aa;">
                检测到您的账号 <strong style="color:#e4e4e7;">{{username}}</strong> 触发安全登录或重要变更事件：
              </p>
            </td>
          </tr>
          <tr>
            <td style="padding:18px 24px;">
              <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background-color:#18181b;border:1px solid #27272a;border-radius:12px;">
                <tr>
                  <td style="padding:10px 14px;font-size:12px;color:#a1a1aa;">来源 IP</td>
                  <td align="right" style="padding:10px 14px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px;color:#ffffff;">{{ip}}</td>
                </tr>
                <tr>
                  <td style="padding:10px 14px;border-top:1px solid #27272a;font-size:12px;color:#a1a1aa;">事件时间</td>
                  <td align="right" style="padding:10px 14px;border-top:1px solid #27272a;font-size:12px;color:#e4e4e7;">{{time}}</td>
                </tr>
              </table>
            </td>
          </tr>
          <tr>
            <td style="padding:14px 24px 18px;background-color:#0d0d10;border-top:1px solid #27272a;font-size:11px;line-height:1.55;color:#71717a;">
              <p style="margin:0;">如果非本人操作，请立即更换密码并吊销可疑 API 密钥。</p>
              <p style="margin:4px 0 0;color:#a1a1aa;">{{contact_text}}</p>
            </td>
          </tr>
        </table>
      </td>
    </tr>
  </table>
</body>
</html>"##
        .to_string()
}

pub(crate) const LOW_BALANCE_SUBJECT: &str = "{{site_name}} 余额不足提醒";
pub(crate) const LOW_BALANCE_TEMPLATE: &str = "low_balance";
pub(crate) const CHANNEL_LOW_BALANCE_TEMPLATE: &str = "channel_low_balance";
pub(crate) const WECHAT_OFFLINE_TEMPLATE: &str = "wechat_payment_offline";
const CHANNEL_LOW_BALANCE_SUBJECT: &str = "{{site_name}} 渠道余额不足提醒 · {{channel_name}}";

pub(crate) fn balance_email_amount(nano: i64) -> String {
    let cents = nano / (NANO_PER_CNY / 100);
    let sign = if nano < 0 { "-" } else { "" };
    let cents = cents.unsigned_abs();
    format!("{sign}{}.{:02}", cents / 100, cents % 100)
}

pub(crate) fn default_low_balance_html_template() -> String {
    billing_email_html(
        "余额不足提醒",
        "余额提醒",
        "余额不足提醒",
        r#"你好 <strong style="color:#e4e4e7;">{{username}}</strong>，你的账户余额已低于提醒金额。"#,
        &[("当前可用余额", "¥{{balance}}"), ("提醒金额", "¥{{threshold}}")],
        "你可以在控制台的「余额与充值」补充余额、修改提醒金额或关闭提醒。",
    )
}

fn default_channel_low_balance_html_template() -> String {
    billing_email_html(
        "渠道余额不足提醒",
        "渠道余额提醒",
        "渠道余额不足提醒",
        r#"渠道 <strong style="color:#e4e4e7;overflow-wrap:anywhere;">{{channel_name}}</strong> 的可用余额已低于提醒金额。"#,
        &[("当前可用余额（人民币）", "¥{{balance}}"), ("提醒金额", "¥{{threshold}}")],
        "请在控制台的「渠道管理」核对余额并按需补充。余额恢复到提醒金额后，下次跌破时会再次提醒。",
    )
}

pub fn default_email_templates() -> BTreeMap<String, EmailTemplateConfig> {
    let mut map = BTreeMap::new();
    map.insert(
        "register_verify".to_string(),
        EmailTemplateConfig {
            subject: "您的 {{site_name}} 注册验证码".to_string(),
            html: default_verify_email_html_template(),
        },
    );
    map.insert(
        "password_reset".to_string(),
        EmailTemplateConfig {
            subject: "{{site_name}} 密码重置验证码".to_string(),
            html: default_password_reset_html_template(),
        },
    );
    map.insert(
        "recharge_success".to_string(),
        EmailTemplateConfig {
            subject: "{{site_name}} 充值到账通知 (+¥{{amount}})".to_string(),
            html: default_recharge_success_html_template(),
        },
    );
    map.insert(
        "login_alert".to_string(),
        EmailTemplateConfig {
            subject: "{{site_name}} 账号安全登录提醒".to_string(),
            html: default_login_alert_html_template(),
        },
    );
    map.insert(
        LOW_BALANCE_TEMPLATE.to_string(),
        EmailTemplateConfig {
            subject: LOW_BALANCE_SUBJECT.to_string(),
            html: default_low_balance_html_template(),
        },
    );
    map.insert(
        CHANNEL_LOW_BALANCE_TEMPLATE.to_string(),
        EmailTemplateConfig {
            subject: CHANNEL_LOW_BALANCE_SUBJECT.to_string(),
            html: default_channel_low_balance_html_template(),
        },
    );
    map.insert(WECHAT_OFFLINE_TEMPLATE.to_string(), EmailTemplateConfig {
        subject: "{{site_name}} 微信收款监听不可用".into(),
        html: billing_email_html(
            "微信收款监听不可用", "支付提醒", "微信收款监听不可用",
            "系统暂时无法从绑定的微信账号确认收款，用户端已暂停创建微信支付订单。",
            &[("支付方式", "微信扫码支付"), ("监听状态", "不可用")],
            "请进入控制台「系统设置 → 支付设置」，检查微信收款监听状态。如账号已退出，请重新扫码登录。",
        ),
    });
    map
}

pub(crate) fn render_configured_email(
    settings: &SmtpSettings,
    key: &str,
    overrides: Option<(Option<&str>, Option<&str>)>,
    vars: &[(&str, &str)],
) -> (String, String) {
    let defaults = default_email_templates();
    let default = defaults.get(key);
    let configured = settings.email_templates.get(key);
    let (subject_override, html_override) = overrides.unwrap_or_default();
    let nonempty = |value: &str| !value.trim().is_empty();
    let legacy = key == "register_verify" || default.is_none();
    let subject = subject_override.filter(|value| nonempty(value))
        .or_else(|| configured.map(|template| template.subject.as_str()).filter(|value| nonempty(value)))
        .or_else(|| legacy.then_some(settings.verify_email_subject.as_str()))
        .unwrap_or_default();
    let html = html_override.filter(|value| nonempty(value))
        .or_else(|| configured.map(|template| template.html.as_str()).filter(|value| nonempty(value)))
        .or_else(|| legacy.then_some(settings.verify_email_html_template.as_str()))
        .unwrap_or_default();
    (
        render_template_vars(subject, vars, default.map(|template| template.subject.as_str())),
        render_template_vars(html, vars, default.map(|template| template.html.as_str())),
    )
}

pub fn render_template_vars(template: &str, vars: &[(&str, &str)], fallback: Option<&str>) -> String {
    let mut out = if template.trim().is_empty() {
        fallback.unwrap_or_default().to_string()
    } else {
        template.to_string()
    };
    for (key, val) in vars {
        let placeholder = format!("{{{{{key}}}}}");
        let rendered = if *key == "contact_text" {
            if val.trim().is_empty() {
                String::new()
            } else {
                format!("如需协助，请联系：{}", escape_html(val.trim()))
            }
        } else {
            escape_html(val)
        };
        out = out.replace(&placeholder, &rendered);
    }
    out
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[allow(deprecated)]
fn build_tls_connector() -> Result<TlsConnector, String> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS 协议初始化失败: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

async fn read_smtp_response<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> Result<(u16, String), String> {
    let mut full = String::new();
    let mut status = 0u16;
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("读取 SMTP 响应失败: {e}"))?;
        if n == 0 {
            return Err("SMTP 连接意外中断".to_string());
        }
        full.push_str(&line);
        let bytes = line.as_bytes();
        if bytes.len() >= 3 && bytes[0..3].iter().all(u8::is_ascii_digit) {
            status = line[0..3].parse::<u16>().unwrap_or(0);
            if bytes.len() == 3 || bytes[3] != b'-' {
                break;
            }
        } else {
            break;
        }
    }
    Ok((status, full))
}

async fn send_cmd<S: AsyncRead + AsyncWrite + Unpin>(
    reader: &mut BufReader<S>,
    cmd: &str,
    expected_prefix: &[u16],
) -> Result<(u16, String), String> {
    reader
        .get_mut()
        .write_all(cmd.as_bytes())
        .await
        .map_err(|e| format!("发送 SMTP 命令失败: {e}"))?;
    reader
        .get_mut()
        .write_all(b"\r\n")
        .await
        .map_err(|e| format!("发送 SMTP 换行失败: {e}"))?;
    reader
        .get_mut()
        .flush()
        .await
        .map_err(|e| format!("刷新 SMTP 缓冲失败: {e}"))?;

    let (code, resp) = read_smtp_response(reader).await?;
    if !expected_prefix.contains(&code) {
        return Err(format!("SMTP 服务器拒绝 ({code}): {}", resp.trim()));
    }
    Ok((code, resp))
}

async fn run_smtp_session<S: AsyncRead + AsyncWrite + Unpin>(
    mut reader: BufReader<S>,
    cfg: &SmtpSettings,
    recipients: &[&str],
    subject: &str,
    html_body: &str,
    already_greeted: bool,
) -> Result<(), String> {
    if !already_greeted {
        let (banner_code, banner) = read_smtp_response(&mut reader).await?;
        if banner_code != 220 {
            return Err(format!(
                "SMTP 握手失败 ({banner_code}): {}",
                banner.trim()
            ));
        }
        send_cmd(&mut reader, "EHLO refract.local", &[250]).await?;
    }

    let user = cfg.username.trim();
    if !user.is_empty() {
        let (code, _) = send_cmd(&mut reader, "AUTH LOGIN", &[334, 235]).await?;
        if code == 334 {
            send_cmd(&mut reader, &B64.encode(user.as_bytes()), &[334]).await?;
            send_cmd(
                &mut reader,
                &B64.encode(cfg.password.as_bytes()),
                &[235],
            )
            .await?;
        }
    }

    let from_addr = if cfg.from_email.trim().is_empty() {
        user
    } else {
        cfg.from_email.trim()
    };
    if from_addr.is_empty() || !from_addr.contains('@') {
        return Err("请先配置有效的发件人邮箱地址".to_string());
    }

    send_cmd(
        &mut reader,
        &format!("MAIL FROM:<{from_addr}>"),
        &[250],
    )
    .await?;
    for email in recipients {
        send_cmd(&mut reader, &format!("RCPT TO:<{}>", email.trim()), &[250, 251]).await?;
    }
    send_cmd(&mut reader, "DATA", &[354]).await?;

    let from_name_header = if cfg.from_name.trim().is_empty() {
        format!("<{from_addr}>")
    } else {
        format!(
            "=?UTF-8?B?{}?= <{from_addr}>",
            B64.encode(cfg.from_name.trim().as_bytes())
        )
    };
    let subject_b64 = format!("=?UTF-8?B?{}?=", B64.encode(subject.as_bytes()));
    let encoded_body = B64.encode(html_body.as_bytes());
    let wrapped_body: Vec<&str> = encoded_body
        .as_bytes()
        .chunks(76)
        .filter_map(|c| std::str::from_utf8(c).ok())
        .collect();

    let to_header = match recipients {
        [email] => format!("<{}>", email.trim()),
        _ => "undisclosed-recipients:;".to_string(),
    };
    let message = format!(
        "From: {from_name_header}\r\n\
         To: {to_header}\r\n\
         Subject: {subject_b64}\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/html; charset=UTF-8\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}\r\n\
         .\r\n",
        wrapped_body.join("\r\n")
    );

    reader
        .get_mut()
        .write_all(message.as_bytes())
        .await
        .map_err(|e| format!("写入邮件正文失败: {e}"))?;
    reader
        .get_mut()
        .flush()
        .await
        .map_err(|e| format!("提交邮件数据失败: {e}"))?;

    let (data_code, data_resp) = read_smtp_response(&mut reader).await?;
    if data_code != 250 {
        return Err(format!(
            "SMTP 发送被拒绝 ({data_code}): {}",
            data_resp.trim()
        ));
    }

    let _ = send_cmd(&mut reader, "QUIT", &[221, 250]).await;
    Ok(())
}

/// Sends an HTML email using `implicit_tls` (SMTPS/465), `starttls` (587), or plain TCP.
pub async fn send_smtp_html_email(
    cfg: &SmtpSettings,
    to_email: &str,
    subject: &str,
    html_body: &str,
) -> Result<(), String> {
    send_smtp_html_email_to_recipients(cfg, &[to_email], subject, html_body).await
}

pub(crate) fn valid_smtp_recipient(email: &str) -> bool {
    let email = email.trim();
    email.split_once('@').is_some_and(|(user, domain)| !user.is_empty() && !domain.is_empty() && !domain.contains('@'))
        && !email.contains(|ch: char| ch.is_whitespace() || ch.is_control() || matches!(ch, '<' | '>' | ',' | ';'))
}

pub(crate) async fn send_smtp_html_email_to_recipients(
    cfg: &SmtpSettings,
    recipients: &[&str],
    subject: &str,
    html_body: &str,
) -> Result<(), String> {
    let host = cfg.host.trim();
    if host.is_empty() {
        return Err("SMTP 服务器地址不能为空".to_string());
    }
    if recipients.is_empty() || recipients.iter().any(|email| !valid_smtp_recipient(email)) {
        return Err("收件人邮箱格式无效".to_string());
    }
    let port = if cfg.port == 0 { 465 } else { cfg.port };
    let addr = format!("{host}:{port}");
    let tls_mode = cfg.tls_mode.trim().to_ascii_lowercase();

    timeout(Duration::from_secs(18), async {
        let tcp = TcpStream::connect(&addr)
            .await
            .map_err(|e| format!("无法连接 SMTP 服务器 {addr}: {e}"))?;

        if tls_mode == "implicit_tls" || tls_mode == "ssl" || tls_mode == "tls" {
            let connector = build_tls_connector()?;
            let server_name = ServerName::try_from(host.to_string())
                .map_err(|_| format!("无效的 SMTP 主机名: {host}"))?;
            let tls_stream = connector
                .connect(server_name, tcp)
                .await
                .map_err(|e| format!("SMTP TLS 握手失败: {e}"))?;
            run_smtp_session(
                BufReader::new(tls_stream),
                cfg,
                recipients,
                subject,
                html_body,
                false,
            )
            .await
        } else if tls_mode == "starttls" {
            let mut reader = BufReader::new(tcp);
            let (banner_code, banner) = read_smtp_response(&mut reader).await?;
            if banner_code != 220 {
                return Err(format!(
                    "SMTP 握手失败 ({banner_code}): {}",
                    banner.trim()
                ));
            }
            send_cmd(&mut reader, "EHLO refract.local", &[250]).await?;
            send_cmd(&mut reader, "STARTTLS", &[220]).await?;
            let tcp_inner = reader.into_inner();
            let connector = build_tls_connector()?;
            let server_name = ServerName::try_from(host.to_string())
                .map_err(|_| format!("无效的 SMTP 主机名: {host}"))?;
            let tls_stream = connector
                .connect(server_name, tcp_inner)
                .await
                .map_err(|e| format!("SMTP STARTTLS 升级失败: {e}"))?;
            let mut tls_reader = BufReader::new(tls_stream);
            send_cmd(&mut tls_reader, "EHLO refract.local", &[250]).await?;
            run_smtp_session(tls_reader, cfg, recipients, subject, html_body, true).await
        } else {
            run_smtp_session(
                BufReader::new(tcp),
                cfg,
                recipients,
                subject,
                html_body,
                false,
            )
            .await
        }
    })
    .await
    .map_err(|_| "发送邮件超时（18秒），请检查 SMTP 主机、端口或加密模式配置".to_string())?
}
