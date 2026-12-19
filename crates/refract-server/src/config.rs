use std::{env, path::PathBuf};

use refract_upstream::MihomoConfig;

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub listen_addr: String,
    pub node_name: Option<String>,
    pub node_control_dir: Option<PathBuf>,
    pub database_url: Option<String>,
    pub redis_url: Option<String>,
    pub pg_max_connections: u32,
    pub admin_token: String,
    pub web_dir: Option<PathBuf>,
    pub mihomo: Option<MihomoConfig>,
    pub ledger_batch_size: usize,
    pub ledger_flush_ms: u64,
    pub local_logs_path: Option<PathBuf>,
}

impl ServerConfig {
    pub fn from_env() -> Self {
        let listen_addr =
            env::var("REFRACT_LISTEN_ADDR").unwrap_or_else(|_| "127.0.0.1:5173".to_string());
        let node_name = env::var("REFRACT_NODE_NAME")
            .ok()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        let node_control_dir = env::var_os("REFRACT_HA_CONTROL_DIR")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        let database_url = env::var("DATABASE_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let redis_url = env::var("REDIS_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let pg_max_connections = env::var("PG_MAX_CONNECTIONS")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(10);
        let admin_token =
            env::var("REFRACT_ADMIN_TOKEN").unwrap_or_else(|_| "refract-local-admin".to_string());
        let web_dir = env::var("REFRACT_WEB_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let candidate = PathBuf::from("web/dist");
                if candidate.join("index.html").is_file() {
                    Some(candidate)
                } else {
                    None
                }
            });
        let ledger_batch_size = env::var("LEDGER_BATCH_SIZE")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(100);
        let ledger_flush_ms = env::var("LEDGER_FLUSH_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(300);
        let local_logs_path = env::var("REFRACT_LOCAL_LOGS_PATH")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"))
            .map(PathBuf::from);

        let mihomo = env::var("MIHOMO_CONTROLLER_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|controller_url| MihomoConfig {
                controller_url,
                controller_secret: env::var("MIHOMO_CONTROLLER_SECRET")
                    .ok()
                    .filter(|s| !s.trim().is_empty()),
                mixed_proxy_url: env::var("MIHOMO_MIXED_PROXY_URL")
                    .unwrap_or_else(|_| "http://127.0.0.1:7890".to_string()),
                ..MihomoConfig::default()
            });

        Self {
            listen_addr,
            node_name,
            node_control_dir,
            database_url,
            redis_url,
            pg_max_connections,
            admin_token,
            web_dir,
            mihomo,
            ledger_batch_size,
            ledger_flush_ms,
            local_logs_path,
        }
    }
}
