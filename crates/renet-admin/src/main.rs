//! renet-admin：Web 管理控制台
//!
//! 用法：
//!   renet-admin [config_path]
//!
//! 默认配置文件：`admin.toml`

mod cluster;
mod db;
mod handlers;
mod state;
mod templates;

use std::sync::Arc;

use anyhow::{Context, Result};
use axum::{
    routing::{get, post},
    Router,
};
use serde::Deserialize;
use tower::ServiceBuilder;
use tower_http::trace::TraceLayer;
use tower_sessions::{MemoryStore, SessionManagerLayer};

use db::Db;
use state::AppState;

// ── 配置 ──────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct Config {
    #[serde(default = "default_bind")]
    bind: String,
    #[serde(default = "default_db_path")]
    db_path: String,
    redis: RedisConf,
}

fn default_bind() -> String { "0.0.0.0:8080".into() }
fn default_db_path() -> String { "admin_db".into() }

#[derive(Debug, Deserialize)]
struct RedisConf {
    url: String,
    #[serde(default = "default_redis_key")]
    key: String,
}

fn default_redis_key() -> String { "renet:cluster:nodes".into() }

// ── 入口 ──────────────────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> Result<()> {
    // 初始化日志
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "renet_admin=info,tower_http=info".into()),
        )
        .init();

    // 加载配置
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "admin.toml".to_string());

    let raw = std::fs::read_to_string(&config_path)
        .with_context(|| format!("无法读取配置文件: {}", config_path))?;
    let cfg: Config =
        toml::from_str(&raw).with_context(|| format!("配置文件格式错误: {}", config_path))?;

    // 打开数据库
    let db = Arc::new(Db::open(&cfg.db_path)?);

    // 应用状态
    let state = AppState {
        db,
        redis_url: cfg.redis.url.clone(),
        redis_key: cfg.redis.key.clone(),
    };

    // Session 存储（内存，重启后失效）
    let session_store = MemoryStore::default();
    let session_layer = SessionManagerLayer::new(session_store)
        .with_secure(false)
        .with_expiry(tower_sessions::Expiry::OnInactivity(
            tower_sessions::cookie::time::Duration::hours(8),
        ));

    // 路由
    let app = Router::new()
        // 首页 → 跳转
        .route("/", get(handlers::users::get_index))
        // 认证
        .route("/login", get(handlers::auth::get_login).post(handlers::auth::post_login))
        .route("/logout", post(handlers::auth::post_logout))
        .route("/apply", get(handlers::auth::get_apply).post(handlers::auth::post_apply))
        // 集群监控
        .route("/cluster", get(handlers::cluster::get_cluster))
        .route("/cluster/node/:name/edit",
            get(handlers::cluster::get_edit_node).post(handlers::cluster::post_edit_node))
        .route("/cluster/node/:name/remove", post(handlers::cluster::post_remove_node))
        .route("/cluster/node/:name/metrics-toggle", post(handlers::cluster::post_toggle_node_metrics))
        .route("/cluster/metrics/global-toggle", post(handlers::cluster::post_toggle_global_metrics))
        .route("/cluster/node/:name/live-metrics", get(handlers::cluster::get_node_live_metrics))
        .route("/cluster/node/:name/live-metrics/:action", post(handlers::cluster::post_node_metrics_action))
        // 用户管理（管理员）
        .route("/users", get(handlers::users::get_users))
        .route("/users/:username/role", post(handlers::users::post_change_role))
        .route("/users/:username/delete", post(handlers::users::post_delete_user))
        // 注册审批（管理员）
        .route("/applications", get(handlers::users::get_applications))
        .route("/applications/:id/review", post(handlers::users::post_review_application))
        .layer(
            ServiceBuilder::new()
                .layer(TraceLayer::new_for_http())
                .layer(session_layer),
        )
        .with_state(state);

    tracing::info!("renet-admin 启动，监听 http://{}", cfg.bind);
    tracing::info!("Redis: {} key={}", cfg.redis.url, cfg.redis.key);

    let listener = tokio::net::TcpListener::bind(&cfg.bind)
        .await
        .with_context(|| format!("绑定地址失败: {}", cfg.bind))?;

    axum::serve(listener, app).await?;
    Ok(())
}
