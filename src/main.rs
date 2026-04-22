//! renet 服务节点启动入口
//!
//! 用法：
//!   renet-server [config_path]
//!
//! 若不指定配置文件路径，默认读取 `config.toml`。

mod logging;

use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use tracing::info;

use logging::LogConf;
use renet::{
    ClusterConfig, ClusterNode, ClusterService, Engine, GateConfig, GateService,
    NodeDiscovery, StaticDiscovery,
    RedisDiscovery, RedisDiscoveryConfig,
};
use redis::AsyncCommands as _;

// ── 配置结构体 ────────────────────────────────────────────────────────────────

/// 顶层配置文件结构
#[derive(Debug, Deserialize)]
struct Config {
    /// 日志配置（可选）
    #[serde(default)]
    log: LogConf,
    /// TCP 网关配置（可选）
    gate: Option<GateConf>,
    /// 集群节点配置（可选）
    cluster: Option<ClusterConf>,
}

#[derive(Debug, Deserialize)]
struct GateConf {
    /// 监听地址，例如 "0.0.0.0:8888"
    listen_addr: String,
}

#[derive(Debug, Deserialize)]
struct ClusterConf {
    /// 本节点名称（全局唯一，人类可读；`node_id` 由此哈希派生）
    node_name: String,
    /// 本节点集群通信监听地址（可选）。
    ///
    /// - **填写**：绑定此地址并在启动时将其注册到 Redis（或作为静态对端地址使用）。
    /// - **省略**：必须同时配置 `[cluster.redis]`；启动时从 Redis 读取本节点
    ///   预先配置的地址，适用于地址由运维/部署系统集中管理的场景。
    listen_addr: Option<String>,
    /// 节点发现刷新间隔（秒，默认 60）
    #[serde(default = "default_discovery_interval")]
    discovery_interval_secs: u64,
    /// 最大重连等待（秒，默认 30）
    #[serde(default = "default_max_reconnect")]
    max_reconnect_interval_secs: u64,
    /// 静态节点列表（当未配置 `redis` 时使用）
    #[serde(default)]
    peers: Vec<PeerConf>,
    /// Redis 节点发现配置（可选；存在时优先于 `peers`）
    redis: Option<RedisConf>,
    /// 实时指标 HTTP 监听端口（可选）。
    ///
    /// 配置后，节点会在该端口启动一个轻量 HTTP 服务，暴露
    /// `GET /metrics`，返回当前所有 Actor 的实时快照（JSON）。
    /// Admin 端点击“实时获取”按钮时会通过该端口直接拉取最新数据。
    metrics_http_port: Option<u16>,
}

fn default_discovery_interval() -> u64 { 60 }
fn default_max_reconnect() -> u64 { 30 }

#[derive(Debug, Deserialize)]
struct PeerConf {
    /// 对端节点名称（node_id 由此哈希派生）
    node_name: String,
    addr: String,
}

/// Redis 节点发现配置（`[cluster.redis]`）
#[derive(Debug, Deserialize)]
struct RedisConf {
    /// Redis URL：`redis://[:password@]host:port[/db]`
    url: String,
    /// Hash key 名（默认 `renet:cluster:nodes`）
    key: Option<String>,
    /// 节点存活 TTL（秒，0 = 永久，默认 60）
    register_ttl_secs: Option<u64>,
}

// ── 入口 ──────────────────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> Result<()> {
    // 从命令行第一个参数读取配置文件路径，默认 config.toml
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "config.toml".to_string());

    // 加载并解析配置文件
    let raw = std::fs::read_to_string(&config_path)
        .with_context(|| format!("无法读取配置文件: {}", config_path))?;
    let cfg: Config =
        toml::from_str(&raw).with_context(|| format!("配置文件格式错误: {}", config_path))?;

    // 初始化日志（_guard 必须持有到 main 退出）
    let _guard = logging::init_logging(&cfg.log)?;

    info!("加载配置文件: {}", config_path);

    // 启动引擎（带指标采集）
    let engine = Engine::new_with_metrics(true);

    // 启动 Gate 服务（如配置了 gate 段）
    if let Some(gate_cfg) = cfg.gate {
        info!("启动 GateService，监听 {}", gate_cfg.listen_addr);
        engine.spawn(GateService::new(GateConfig {
            listen_addr: gate_cfg.listen_addr,
            agent_handle: 0,
        }))?;
    }

    // 启动 Cluster 服务（如配置了 cluster 段）
    if let Some(cluster_cfg) = cfg.cluster {
        let discovery_interval =
            Duration::from_secs(cluster_cfg.discovery_interval_secs);
        let max_reconnect =
            Duration::from_secs(cluster_cfg.max_reconnect_interval_secs);

        // 解析监听地址：本地配置优先，否则从 Redis 读取
        let listen_addr = resolve_listen_addr(&cluster_cfg).await?;

        // 构建节点发现策略
        let discovery = build_discovery(&cluster_cfg)?;

        // 提前提取，避免 cluster_cfg.node_name 被 move 后无法访问
        let metrics_http_port = cluster_cfg.metrics_http_port;
        let node_name = cluster_cfg.node_name.clone();
        let node_metrics_redis = cluster_cfg.redis.as_ref().map(|r| (
            r.url.clone(),
            r.key.clone().unwrap_or_else(|| "renet:cluster:nodes".into()),
        ));

        info!(
            "启动 ClusterService，node_name={}, 监听 {}, discovery_interval={:?}",
            node_name, listen_addr, discovery_interval
        );

        let mut cluster_config = ClusterConfig::with_name(
            cluster_cfg.node_name,
            listen_addr,
            discovery,
            discovery_interval,
        )
        .with_max_reconnect(max_reconnect);

        engine.spawn(ClusterService::new(cluster_config))?;

        // 实时指标 HTTP 端点（可选）
        if let Some(port) = metrics_http_port {
            // 将指标端口写入 Redis，供 admin 端实时拉取时定位
            if let Some((redis_url, redis_key)) = &node_metrics_redis {
                let port_key = format!("{}:metrics_port:{}", redis_key, node_name);
                if let Ok(client) = redis::Client::open(redis_url.as_str()) {
                    if let Ok(mut conn) = client.get_multiplexed_tokio_connection().await {
                        let _: redis::RedisResult<()> =
                            conn.set(&port_key, port.to_string()).await;
                        info!("指标端口已注册到 Redis：{} = {}", port_key, port);
                    }
                }
            }

            // 启动轻量 HTTP 服务，暴露三个接口：
            //   GET  /metrics         → JSON { enabled, actors: [...] }
            //   POST /metrics/enable  → 开启指标采集
            //   POST /metrics/disable → 关闭指标采集并清零计数器
            let registry_for_http = std::sync::Arc::clone(engine.registry());
            let metrics_for_http = engine.metrics().map(std::sync::Arc::clone);
            let bind_addr = format!("0.0.0.0:{}", port);

            tokio::spawn(async move {
                #[derive(serde::Serialize)]
                struct MetricsResp {
                    enabled: bool,
                    actors: Vec<renet::ServiceSnapshot>,
                }

                let reg_get = std::sync::Arc::clone(&registry_for_http);
                let m_get = metrics_for_http.clone();
                let get_handler = move || {
                    let reg = std::sync::Arc::clone(&reg_get);
                    let m = m_get.clone();
                    async move {
                        axum::Json(MetricsResp {
                            enabled: m.as_ref().map(|x| x.is_enabled()).unwrap_or(false),
                            actors: reg.snapshot_services(),
                        })
                    }
                };

                let m_enable = metrics_for_http.clone();
                let enable_handler = move || {
                    let m = m_enable.clone();
                    async move {
                        if let Some(m) = m {
                            m.set_enabled(true);
                            info!("指标采集已开启");
                        }
                        axum::Json(serde_json::json!({"ok": true}))
                    }
                };

                let m_disable = metrics_for_http.clone();
                let disable_handler = move || {
                    let m = m_disable.clone();
                    async move {
                        if let Some(m) = m {
                            m.set_enabled(false);
                            m.reset_stats();
                            info!("指标采集已关闭，计数器已清零");
                        }
                        axum::Json(serde_json::json!({"ok": true}))
                    }
                };

                let app = axum::Router::new()
                    .route("/metrics", axum::routing::get(get_handler))
                    .route("/metrics/enable", axum::routing::post(enable_handler))
                    .route("/metrics/disable", axum::routing::post(disable_handler));

                match tokio::net::TcpListener::bind(&bind_addr).await {
                    Ok(listener) => {
                        info!("实时指标 HTTP 服务启动，监听 http://{}", bind_addr);
                        if let Err(e) = axum::serve(listener, app).await {
                            tracing::error!("实时指标 HTTP 服务错误: {}", e);
                        }
                    }
                    Err(e) => {
                        tracing::error!("无法绑定指标 HTTP 端口 {}: {}", bind_addr, e);
                    }
                }
            });
        }
    }

    info!("节点启动完毕，按 Ctrl+C 退出");
    tokio::signal::ctrl_c().await?;
    info!("节点正在关闭");
    Ok(())
}

// ── Discovery 构建辅助 ────────────────────────────────────────────────────────

/// 解析本节点的监听地址。
///
/// 优先级：
/// 1. 本地配置中填写了 `listen_addr` → 直接使用
/// 2. 本地配置省略 `listen_addr` + 配置了 `[cluster.redis]`
///    → 连接 Redis，执行 `HGET {key} {node_name}` 读取预配置的地址
/// 3. 两者都缺失 → 报错退出
///
/// 场景 2 适用于地址由运维/部署系统集中写入 Redis 的环境，
/// 节点本身只需知道自己的 `node_name` 和 Redis 地址即可启动。
async fn resolve_listen_addr(cluster_cfg: &ClusterConf) -> Result<String> {
    // 本地有配置，直接返回
    if let Some(addr) = &cluster_cfg.listen_addr {
        return Ok(addr.clone());
    }

    // 需要从 Redis 读取
    let redis_cfg = cluster_cfg.redis.as_ref().with_context(|| {
        format!(
            "节点 `{}` 未配置 listen_addr，且无 [cluster.redis]，无法确定监听地址",
            cluster_cfg.node_name
        )
    })?;

    let key = redis_cfg
        .key
        .as_deref()
        .unwrap_or("renet:cluster:nodes");

    info!(
        "listen_addr 未配置，从 Redis 读取节点 `{}` 的地址（key={}）",
        cluster_cfg.node_name, key
    );

    let client = redis::Client::open(redis_cfg.url.as_str())
        .with_context(|| format!("无法创建 Redis 客户端：{}", redis_cfg.url))?;
    let mut conn = client
        .get_multiplexed_tokio_connection()
        .await
        .with_context(|| format!("连接 Redis 失败：{}", redis_cfg.url))?;

    let addr: Option<String> = conn
        .hget(key, &cluster_cfg.node_name)
        .await
        .with_context(|| {
            format!(
                "Redis HGET `{}` `{}` 失败",
                key, cluster_cfg.node_name
            )
        })?;

    match addr {
        Some(a) => {
            info!("从 Redis 获取到节点 `{}` 地址：{}", cluster_cfg.node_name, a);
            Ok(a)
        }
        None => bail!(
            "Redis key `{}` 中未找到节点 `{}` 的地址，请先写入后再启动",
            key,
            cluster_cfg.node_name
        ),
    }
}

fn build_discovery(cluster_cfg: &ClusterConf) -> Result<Box<dyn NodeDiscovery>> {
    // Redis 优先
    if let Some(redis_cfg) = &cluster_cfg.redis {
        let key = redis_cfg
            .key
            .clone()
            .unwrap_or_else(|| "renet:cluster:nodes".into());
        info!(
            "集群发现模式：Redis（url={} key={}）",
            redis_cfg.url, key
        );
        let discovery = RedisDiscovery::new(RedisDiscoveryConfig {
            url: redis_cfg.url.clone(),
            key,
            register_ttl_secs: redis_cfg.register_ttl_secs.unwrap_or(60),
        })?;
        return Ok(Box::new(discovery));
    }

    // 静态节点列表：node_id 从 node_name 哈希派生
    let peers: Vec<ClusterNode> = cluster_cfg
        .peers
        .iter()
        .map(|p| ClusterNode::named(&p.node_name, &p.addr))
        .collect();
    info!("集群发现模式：静态列表（{} 个节点）", peers.len());
    Ok(Box::new(StaticDiscovery::new(peers)))
}


