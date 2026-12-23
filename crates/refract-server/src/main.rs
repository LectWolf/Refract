use refract_server::{
    AppState, ServerConfig,
    background::{
        spawn_a6_reconciliation_loop, spawn_balance_probe_loop, spawn_codex_version_sync_loop, spawn_failback_probe_loop,
        spawn_group_picker_cache_loop, spawn_low_balance_email_loop,
        spawn_log_partition_maintenance_loop, spawn_model_protocol_persistence_loop, spawn_oauth_persistence_loop,
        spawn_oauth_refresh_loop, spawn_oauth_quota_probe_loop,
        spawn_upstream_rate_probe_loop,
    },
    build_app,
};
use tracing::info;
use tracing_subscriber::{EnvFilter, fmt};

#[tokio::main]
async fn main() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    fmt().with_env_filter(filter).init();

    let mut cfg = ServerConfig::from_env();
    let local_listener = cfg.listen_addr.parse::<std::net::SocketAddr>()
        .is_ok_and(|addr| addr.ip().is_loopback());
    if !local_listener || cfg.database_url.is_some() {
        assert!(
            cfg.admin_token.len() >= 24
                && !matches!(cfg.admin_token.as_str(), "refract-local-admin" | "refract-change-me"),
            "set REFRACT_ADMIN_TOKEN to a unique secret of at least 24 characters"
        );
    }
    if cfg.database_url.is_none()
        && cfg.local_logs_path.is_none()
        && std::env::var("REFRACT_LOCAL_LOGS_PATH").ok().as_deref() != Some("none")
    {
        cfg.local_logs_path = Some(std::path::PathBuf::from(".refract-local/usage_logs.json"));
    }
    let state = AppState::from_config(&cfg)
        .await
        .expect("failed to initialize Refract server state");

    state.start_node_control();

    if state.pg.is_none() {
        info!("Running in local zero-dependency memory mode (no DATABASE_URL set)");
    }

    spawn_failback_probe_loop(state.clone());
    spawn_group_picker_cache_loop(state.clone());
    spawn_log_partition_maintenance_loop(state.clone());
    spawn_upstream_rate_probe_loop(state.clone());
    spawn_balance_probe_loop(state.clone());
    spawn_a6_reconciliation_loop(state.clone());
    refract_server::background::spawn_fingerprint_monitor_loop(state.clone());
    spawn_low_balance_email_loop(state.clone());
    refract_server::wechat_payment::spawn(state.clone());
    spawn_oauth_persistence_loop(state.clone());
    spawn_model_protocol_persistence_loop(state.clone());
    spawn_oauth_refresh_loop(state.clone());
    spawn_oauth_quota_probe_loop(state.clone());
    spawn_codex_version_sync_loop(state.clone());
    refract_server::background::spawn_managed_clash_loop(state.clone());

    let app = build_app(state.clone());
    let listener = tokio::net::TcpListener::bind(&cfg.listen_addr)
        .await
        .expect("failed to bind listen address");
    let maintenance = refract_server::maintenance::start(state.clone(), cfg.node_control_dir.as_deref()).await;

    info!(listen = %cfg.listen_addr, "Refract gateway listening");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(state.clone()))
    .await
    .expect("server exited with error");

    if let Some(maintenance) = maintenance {
        maintenance.abort();
    }
    state.drain_active_generations().await;
    state.creds.shutdown_refreshes().await;
    state.shutdown_ledger().await;
    state.flush_model_protocol_observations().await;
    state.flush_proxy_traffic().await;
}

async fn shutdown_signal(state: AppState) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate()).expect("register SIGTERM handler");
        tokio::select! {
            result = tokio::signal::ctrl_c() => result.expect("listen for SIGINT"),
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await.expect("listen for Ctrl-C");

    state.begin_shutdown();
    info!("Shutting down Refract gateway, draining active HTTP requests");
}
