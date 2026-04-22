//! 节点指标上报到 Redis（仅在 `redis-discovery` feature 启用时编译）
//!
//! [`MetricsReporter`] 在每次心跳周期（与 `discovery.register()` 同频）中：
//! 1. 从 Redis 读取控制键，更新本地 [`NodeMetrics::enabled`]
//! 2. 若采集开关为开，将 [`Registry::snapshot_services()`] 的结果写入 Redis
//!
//! ## 控制键（由 renet-admin 写入）
//!
//! ```text
//! {key}:ctrl:__global__   Hash { "metrics_enabled" -> "0"/"1" }  # 总控
//! {key}:ctrl:{node_name}  Hash { "metrics_enabled" -> "0"/"1" }  # 单节点控制
//! ```
//!
//! 优先级：`global=0` → 全部关闭；`global=1 && node=0` → 该节点关闭。
//! 键不存在时视为 `1`（默认开启）。
//!
//! ## 指标键（由本模块写入）
//!
//! ```text
//! {key}:metrics:{node_name}  Hash {
//!     "_node"       -> JSON { uptime_secs, services_count, enabled }
//!     "ServiceName" -> JSON { handle, pending, capacity, processed, errors, status }
//!     "#3"          -> JSON { ... }   # 未命名服务以 #handle 作为 key
//! }
//! TTL = 2 × discovery_interval_secs
//! ```

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use redis::AsyncCommands;
use renet_core::{NodeMetrics, Registry};
use serde_json::json;
use tracing::warn;

/// Redis 指标上报器
pub struct MetricsReporter {
    pub redis_url: String,
    pub redis_key: String,
    pub node_name: String,
    pub metrics: Arc<NodeMetrics>,
    /// 指标 key 的 TTL = 2 × discovery 间隔，防止历史脏数据常驻
    pub ttl_secs: u64,
}

impl MetricsReporter {
    pub fn new(
        redis_url: impl Into<String>,
        redis_key: impl Into<String>,
        node_name: impl Into<String>,
        metrics: Arc<NodeMetrics>,
        discovery_interval: Duration,
    ) -> Self {
        Self {
            redis_url: redis_url.into(),
            redis_key: redis_key.into(),
            node_name: node_name.into(),
            metrics,
            ttl_secs: (discovery_interval.as_secs() * 2).max(30),
        }
    }

    /// 从 Redis 读取控制键并同步到本地 `NodeMetrics::enabled`。
    ///
    /// 调用失败（Redis 断线等）时静默忽略，保持当前开关状态。
    pub async fn sync_ctrl(&self) {
        let result = self.do_sync_ctrl().await;
        if let Err(e) = result {
            warn!("metrics-reporter: sync ctrl failed: {}", e);
        }
    }

    async fn do_sync_ctrl(&self) -> Result<()> {
        let client = redis::Client::open(self.redis_url.as_str())?;
        let mut conn = client.get_multiplexed_tokio_connection().await?;

        // 1. 总控开关
        let global: Option<String> = conn
            .hget(format!("{}:ctrl:__global__", self.redis_key), "metrics_enabled")
            .await
            .unwrap_or(None);
        if global.as_deref() == Some("0") {
            self.metrics.set_enabled(false);
            return Ok(());
        }

        // 2. 单节点开关
        let node: Option<String> = conn
            .hget(
                format!("{}:ctrl:{}", self.redis_key, self.node_name),
                "metrics_enabled",
            )
            .await
            .unwrap_or(None);
        self.metrics.set_enabled(node.as_deref() != Some("0"));
        Ok(())
    }

    /// 将当前节点的指标快照写入 Redis。
    ///
    /// 若采集未启用则直接返回（不写入任何数据）。
    pub async fn report(&self, registry: &Registry) {
        if let Err(e) = self.do_report(registry).await {
            warn!("metrics-reporter: report failed: {}", e);
        }
    }

    async fn do_report(&self, registry: &Registry) -> Result<()> {
        // 开关关闭时不写入（避免上报假数据）
        if !self.metrics.is_enabled() {
            return Ok(());
        }

        let client = redis::Client::open(self.redis_url.as_str())?;
        let mut conn = client.get_multiplexed_tokio_connection().await?;

        let metrics_key = format!("{}:metrics:{}", self.redis_key, self.node_name);
        let snapshots = registry.snapshot_services();

        // 写节点汇总
        let node_json = json!({
            "uptime_secs":    self.metrics.uptime_secs(),
            "services_count": snapshots.len(),
            "enabled":        true,
        })
        .to_string();
        conn.hset::<_, _, _, ()>(&metrics_key, "_node", node_json).await?;

        // 写每个 actor 的快照
        for snap in &snapshots {
            let field = snap
                .name
                .clone()
                .unwrap_or_else(|| format!("#{}", snap.handle));
            let svc_json = json!({
                "handle":    snap.handle,
                "pending":   snap.queue_pending,
                "capacity":  snap.queue_capacity,
                "load_pct":  snap.load_pct,
                "processed": snap.processed,
                "errors":    snap.errors,
                "status":    snap.status,
            })
            .to_string();
            conn.hset::<_, _, _, ()>(&metrics_key, &field, svc_json).await?;
        }

        // 设置 TTL 防止旧数据常驻
        conn.expire::<_, ()>(&metrics_key, self.ttl_secs as i64)
            .await
            .unwrap_or(());

        Ok(())
    }

    /// 将 `MetricsReporter` 转换为可挂载到 [`ClusterConfig::with_report_fn`] 的回调。
    pub fn into_fn(
        self,
    ) -> Arc<dyn Fn(Arc<renet_core::Registry>) -> futures::future::BoxFuture<'static, ()> + Send + Sync> {
        let reporter = Arc::new(self);
        Arc::new(move |registry: Arc<renet_core::Registry>| {
            let r = Arc::clone(&reporter);
            Box::pin(async move {
                r.sync_ctrl().await;
                r.report(&registry).await;
            }) as futures::future::BoxFuture<'static, ()>
        })
    }
}
