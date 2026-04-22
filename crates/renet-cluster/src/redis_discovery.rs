//! Redis 节点发现
//!
//! 通过 Redis Hash 存储集群节点的「名片」，实现基于 Redis 的自动节点发现与自注册。
//!
//! ## Redis 数据结构
//!
//! ```text
//! HSET {key} {node_name}  {addr}            # 节点地址表（Hash）
//! SET  {key}:alive:{node_name} 1 EX {ttl}  # 节点存活心跳（可选 TTL）
//! ```
//!
//! `node_name` 作为 Hash field key，人类可读且全局唯一。
//! 内部路由使用的 `node_id`（u32）通过 FNV-1a 哈希从 `node_name` 确定性派生，
//! 无需持久化。
//!
//! ## 配置示例
//!
//! ```toml
//! [cluster]
//! node_name   = "game-server-1"   # 人类可读的节点名，也是 Redis Hash field
//! listen_addr = "0.0.0.0:9001"
//!
//! [cluster.redis]
//! url               = "redis://127.0.0.1:6379/0"
//! key               = "renet:cluster:nodes"
//! register_ttl_secs = 60
//! ```
//!
//! ## 行为说明
//!
//! - **`register`**：`HSET {key} {node_name} {addr}`；若开启 TTL，额外写存活心跳键。
//! - **`resolve`**：`HGETALL {key}`，对每个字段用 FNV-1a 派生 node_id。
//! - **心跳续租**：后台发现任务每隔 `discovery_interval` 调用一次 `register`，起心跳作用。

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use redis::AsyncCommands;
use tracing::{debug, info, warn};

use crate::cluster::{ClusterNode, fnv1a_32};
use crate::discovery::NodeDiscovery;

/// Redis 节点发现配置
#[derive(Debug, Clone)]
pub struct RedisDiscoveryConfig {
    /// Redis 连接 URL，格式：`redis://[:password@]host:port[/db]`
    pub url: String,
    /// Redis Hash key 名，默认 `renet:cluster:nodes`
    pub key: String,
    /// 节点存活 TTL（秒）。
    /// - `0`：永久注册（HSET，无过期）
    /// - `> 0`：额外写 `{key}:alive:{node_id}` 键，resolve 时仅返回心跳未过期的节点
    pub register_ttl_secs: u64,
}

impl Default for RedisDiscoveryConfig {
    fn default() -> Self {
        Self {
            url: "redis://127.0.0.1:6379/0".to_string(),
            key: "renet:cluster:nodes".to_string(),
            register_ttl_secs: 60,
        }
    }
}

/// 基于 Redis 的节点发现实现
pub struct RedisDiscovery {
    cfg: RedisDiscoveryConfig,
    client: redis::Client,
}

impl RedisDiscovery {
    /// 创建实例并验证 Redis URL 格式（不实际连接）。
    pub fn new(cfg: RedisDiscoveryConfig) -> Result<Self> {
        let client = redis::Client::open(cfg.url.as_str())
            .with_context(|| format!("redis-discovery: invalid URL `{}`", cfg.url))?;
        info!(
            "redis-discovery: initialized, url={} key={} ttl={}s",
            cfg.url, cfg.key, cfg.register_ttl_secs
        );
        Ok(Self { cfg, client })
    }

    /// 获取一个多路复用异步连接（每次调用共享底层 TCP 连接）。
    async fn conn(&self) -> Result<redis::aio::MultiplexedConnection> {
        self.client
            .get_multiplexed_async_connection()
            .await
            .with_context(|| format!("redis-discovery: cannot connect to `{}`", self.cfg.url))
    }

    /// 检查节点存活键是否存在（TTL 模式下使用）。
    async fn is_alive(
        conn: &mut redis::aio::MultiplexedConnection,
        alive_key: &str,
    ) -> bool {
        conn.exists::<_, bool>(alive_key).await.unwrap_or(false)
    }
}

#[async_trait]
impl NodeDiscovery for RedisDiscovery {
    /// 将本节点注册到 Redis。
    ///
    /// - `HSET {key} {node_name} {addr}`
    /// - 若 `register_ttl_secs > 0`：`SET {key}:alive:{node_name} 1 EX {ttl}`
    async fn register(&self, self_node: &ClusterNode) -> Result<()> {
        let mut conn = self.conn().await?;
        let field = &self_node.name;

        conn.hset::<_, _, _, ()>(&self.cfg.key, field, &self_node.addr)
            .await
            .with_context(|| {
                format!(
                    "redis-discovery: HSET failed for node `{}`",
                    field
                )
            })?;

        if self.cfg.register_ttl_secs > 0 {
            let alive_key = format!("{}:alive:{}", self.cfg.key, field);
            conn.set_ex::<_, _, ()>(&alive_key, 1u8, self.cfg.register_ttl_secs)
                .await
                .with_context(|| {
                    format!(
                        "redis-discovery: SET EX failed for alive key `{}`",
                        alive_key
                    )
                })?;
            debug!(
                "redis-discovery: registered `{}` at {} (alive TTL={}s)",
                field, self_node.addr, self.cfg.register_ttl_secs
            );
        } else {
            debug!(
                "redis-discovery: registered `{}` at {} (no TTL)",
                field, self_node.addr
            );
        }

        Ok(())
    }

    /// 从 Redis 读取所有节点名片。
    ///
    /// Hash field 即 `node_name`，value 即 `addr`。
    /// `node_id` 由 `node_name` 通过 FNV-1a 哈希派生，无需额外字段。
    async fn resolve(&self) -> Result<Vec<ClusterNode>> {
        let mut conn = self.conn().await?;

        let map: std::collections::HashMap<String, String> =
            conn.hgetall(&self.cfg.key).await.with_context(|| {
                format!("redis-discovery: HGETALL `{}` failed", self.cfg.key)
            })?;

        if map.is_empty() {
            warn!(
                "redis-discovery: key `{}` is empty — no peers found",
                self.cfg.key
            );
            return Ok(vec![]);
        }

        let mut nodes = Vec::with_capacity(map.len());

        for (node_name, addr) in map {
            // TTL 模式：检查存活心跳
            if self.cfg.register_ttl_secs > 0 {
                let alive_key = format!("{}:alive:{}", self.cfg.key, node_name);
                if !Self::is_alive(&mut conn, &alive_key).await {
                    debug!(
                        "redis-discovery: `{}` alive key expired, skipping",
                        node_name
                    );
                    continue;
                }
            }

            // node_id 从名字 FNV-1a 派生
            let node_id = fnv1a_32(node_name.as_bytes());
            if node_id == 0 {
                warn!("redis-discovery: hash collision (node_id=0) for `{}`, skipping", node_name);
                continue;
            }

            nodes.push(ClusterNode { node_id, addr, name: node_name });
        }

        debug!(
            "redis-discovery: resolved {} peer(s) from key `{}`",
            nodes.len(),
            self.cfg.key
        );

        Ok(nodes)
    }
}
