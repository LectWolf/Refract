use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::PathBuf,
    pin::Pin,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use chrono::{Days, NaiveDate, Utc};
use refract_upstream::MihomoController;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
    task::JoinHandle,
};

use crate::state::AppState;

const CONTROLLER: &str = "http://127.0.0.1:39091";

#[derive(Clone, Default, Serialize, Deserialize)]
struct Traffic {
    total: u64,
    daily: BTreeMap<NaiveDate, u64>,
}

struct Listener {
    port: u16,
    active: Arc<AtomicU32>,
    bytes: Arc<AtomicU64>,
    task: JoinHandle<()>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
struct Runtime {
    child: Option<Child>,
    config: Option<Value>,
    listeners: HashMap<String, Listener>,
    traffic: HashMap<String, Traffic>,
}

pub(crate) struct ClashRuntime {
    dir: PathBuf,
    runtime: tokio::sync::Mutex<Runtime>,
}

impl ClashRuntime {
    pub(crate) fn bundled() -> Option<Self> {
        if !std::path::Path::new("/usr/local/bin/mihomo").is_file() {
            return None;
        }
        let dir = PathBuf::from("/app/data/mihomo");
        let traffic = fs::read(dir.join("traffic.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Some(Self {
            dir,
            runtime: tokio::sync::Mutex::new(Runtime {
                traffic,
                ..Default::default()
            }),
        })
    }

    pub(crate) async fn sync(
        &self,
        state: &AppState,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut live = self.runtime.lock().await;
        let (subs, nodes) = {
            let records = state.records.read().await;
            (
                records.clash_subscriptions.clone(),
                records.managed_proxies.clone(),
            )
        };
        if subs.is_empty() && live.child.is_none() {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)?;
        let mut providers = serde_json::Map::new();
        for sub in subs.iter().filter(|sub| sub.enabled) {
            let provider = format!("profile-{}", sub.id);
            if let Some(url) = sub.url.as_ref() {
                providers.insert(provider, json!({"type":"http","url":url,"proxy":"DIRECT","interval":3600,"header":{"User-Agent":["clash.meta/1.18"]}}));
            } else if let Some(raw) = sub.raw_content.as_ref() {
                let file = format!("{provider}.yaml");
                if !sub
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    continue;
                }
                if fs::read(self.dir.join(&file)).ok().as_deref() != Some(raw.as_bytes()) {
                    write_private(self.dir.join(&file), raw.as_bytes())?;
                }
                providers.insert(provider, json!({"type":"file","path":file}));
            }
        }
        let selected: Vec<_> = nodes
            .iter()
            .filter(|node| node.kind == "clash_node" && node.enabled && node.proxy_url.is_none())
            .filter_map(|node| {
                let provider = format!("profile-{}", node.source_subscription_id.as_deref()?);
                providers
                    .contains_key(&provider)
                    .then_some((node, provider))
            })
            .collect();
        let mut groups = Vec::new();
        let mut listeners = Vec::new();
        let mut used: std::collections::HashSet<u16> = live
            .listeners
            .values()
            .map(|listener| listener.port)
            .collect();
        let mut endpoints = HashMap::new();
        for (node, provider) in selected {
            let listener = if let Some(listener) = live.listeners.get(&node.id) {
                listener
            } else {
                let port = (40000..44000)
                    .find(|port| !used.contains(port))
                    .ok_or("Clash listener capacity exhausted")?;
                used.insert(port);
                let listener = start_listener(port).await?;
                live.listeners.entry(node.id.clone()).or_insert(listener)
            };
            let group = format!("node-{}", node.id);
            let filter = regex_literal(&node.name);
            groups.push(json!({"name":group,"type":"select","use":[provider],"filter":filter,"empty-fallback":"REJECT"}));
            listeners.push(json!({"name":group,"type":"socks","listen":"127.0.0.1","port":listener.port,"proxy":group,"udp":false}));
            endpoints.insert(node.id.clone(), listener_url(listener.port));
        }
        let config = json!({"log-level":"warning","external-controller":"127.0.0.1:39091","allow-lan":false,"ipv6":true,
            "proxy-providers":providers,"proxy-groups":groups,"listeners":listeners,"rules":["MATCH,REJECT"]});
        let running = match live.child.as_mut() {
            Some(child) => child.try_wait()?.is_none(),
            None => false,
        };
        if running && live.config.as_ref() == Some(&config) {
            return Ok(());
        }
        let path = self.dir.join("config.json");
        write_private(path.clone(), &serde_json::to_vec(&config)?)?;
        let controller = MihomoController::new(refract_upstream::MihomoConfig {
            controller_url: CONTROLLER.to_string(),
            ..Default::default()
        });
        if running {
            controller
                .reload_config(path.to_str().ok_or("invalid Mihomo path")?)
                .await?;
        } else if !listeners.is_empty() {
            live.child = Some(
                Command::new("/usr/local/bin/mihomo")
                    .arg("-d")
                    .arg(&self.dir)
                    .arg("-f")
                    .arg(path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()?,
            );
            let mut ready = false;
            for _ in 0..30 {
                if controller.list_proxies().await.is_ok() {
                    ready = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            if !ready {
                return Err("Mihomo controller did not start".into());
            }
        }
        live.collect_traffic(today());
        live.listeners.retain(|id, _| endpoints.contains_key(id));
        live.config = Some(config);
        state.clients.set_managed_clash_nodes(endpoints).await;
        Ok(())
    }

    pub(crate) async fn traffic(&self) -> HashMap<String, Value> {
        let mut live = self.runtime.lock().await;
        let today = today();
        live.collect_traffic(today);
        live.listeners.iter().map(|(id, listener)| {
            let stats = live.traffic.get(id);
            let daily: Vec<_> = (0..7).rev().filter_map(|ago| today.checked_sub_days(Days::new(ago)))
                .map(|date| json!({"date":date,"bytes":stats.and_then(|s| s.daily.get(&date)).copied().unwrap_or(0)})).collect();
            (id.clone(), json!({"today_bytes":stats.and_then(|s| s.daily.get(&today)).copied().unwrap_or(0),
                "total_bytes":stats.map_or(0, |s| s.total), "active_connections":listener.active.load(Ordering::Relaxed), "daily":daily}))
        }).collect()
    }

    pub(crate) async fn flush(&self) {
        if !self.dir.is_dir() {
            return;
        }
        let mut live = self.runtime.lock().await;
        live.collect_traffic(today());
        if let Ok(bytes) = serde_json::to_vec(&live.traffic) {
            let _ = write_private(self.dir.join("traffic.json"), &bytes);
        }
    }
}

impl Runtime {
    fn collect_traffic(&mut self, today: NaiveDate) {
        for (id, listener) in &self.listeners {
            let bytes = listener.bytes.swap(0, Ordering::Relaxed);
            if bytes == 0 {
                continue;
            }
            let record = self.traffic.entry(id.clone()).or_default();
            record.total = record.total.saturating_add(bytes);
            let daily = record.daily.entry(today).or_default();
            *daily = daily.saturating_add(bytes);
            record
                .daily
                .retain(|date, _| (today - *date).num_days() < 7);
        }
    }
}

fn today() -> NaiveDate {
    Utc::now()
        .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
        .date_naive()
}

fn listener_url(port: u16) -> String {
    format!("socks5h://127.0.0.1:{}", port + 5000)
}

fn write_private(path: PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let temp = path.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&temp)?.write_all(bytes)?;
    fs::rename(temp, path)
}

fn regex_literal(value: &str) -> String {
    let mut text = String::from("^");
    for ch in value.chars() {
        if r"\.+*?()|[]{}^$".contains(ch) {
            text.push('\\');
        }
        text.push(ch);
    }
    text.push('$');
    text
}

struct MeteredStream {
    stream: TcpStream,
    bytes: Arc<AtomicU64>,
}

impl AsyncRead for MeteredStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for MeteredStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(cx, buf);
        if let Poll::Ready(Ok(count)) = written {
            self.bytes.fetch_add(count as u64, Ordering::Relaxed);
        }
        written
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

async fn start_listener(port: u16) -> std::io::Result<Listener> {
    let socket = TcpListener::bind(("127.0.0.1", port + 5000)).await?;
    let active = Arc::new(AtomicU32::new(0));
    let bytes = Arc::new(AtomicU64::new(0));
    let active_count = active.clone();
    let traffic_count = bytes.clone();
    let task = tokio::spawn(async move {
        while let Ok((client, _)) = socket.accept().await {
            let bytes = traffic_count.clone();
            let active = active_count.clone();
            tokio::spawn(async move {
                let Ok(upstream) = TcpStream::connect(("127.0.0.1", port)).await else {
                    return;
                };
                let mut client = MeteredStream {
                    stream: client,
                    bytes: bytes.clone(),
                };
                let mut upstream = MeteredStream {
                    stream: upstream,
                    bytes,
                };
                active.fetch_add(1, Ordering::Relaxed);
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                active.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });
    Ok(Listener {
        port,
        active,
        bytes,
        task,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn quotes_mihomo_node_names_for_exact_matching() {
        assert_eq!(
            super::regex_literal("HK [01] | 3.5x"),
            r"^HK \[01\] \| 3\.5x$"
        );
    }
}
