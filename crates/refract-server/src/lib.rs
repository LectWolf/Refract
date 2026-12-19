mod antigravity_usage;
mod a6_reconciliation;
mod rewards;
pub mod background;
mod clash;
mod fingerprint;
pub mod config;
mod group_cache;
mod image_form;
mod node_control;
pub mod oauth_lock;
pub mod payment;
pub mod pipeline;
mod public_performance;
pub mod routes;
mod request_encoding;
mod redeem_secret;
pub mod smtp;
pub mod state;
mod subscription_cost;
pub mod wechat_payment;

pub const APP_VERSION: &str = "0.1.2.79";
pub const REPO_URL: &str = "https://github.com/LectWolf/Refract";

pub use config::ServerConfig;
pub use routes::build_app;
pub use state::{AppState, DEFAULT_LOCAL_DEV_KEY};
