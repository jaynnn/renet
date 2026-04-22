//! Redis 节点监控数据查询
//!
//! 仅从 Redis 读取节点发现数据（地址、存活状态、实时端口）。
//! Actor 指标通过节点 HTTP 端点实时拉取，不再依赖 Redis push。

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use redis::AsyncCommands;
use serde::{Deserialize, Serialize};

/// 单节点快照
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeInfo {
    /// 节点名称（Redis Hash field）
    pub name: String,
    /// 集群监听地址
    pub addr: String,
    /// 节点存活（alive key 是否存在）
    pub alive: bool,
    /// alive key 剩余 TTL（秒）；-1 = 永久；-2 = 不存在
    pub ttl_secs: i64,
    /// 实时指标 HTTP 端口（节点启动时写入 Redis，供 admin 直接拉取）
    pub metrics_port: Option<u16>,
    /// 最后更新时间（本次抓取时间）
    pub fetched_at: DateTime<Utc>,
}

/// 全集群快照
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterSnapshot {
    pub nodes: Vec<NodeInfo>,
    pub fetched_at: DateTime<Utc>,
    /// Redis key 前缀（与节点发现共用）
    pub redis_key: String,
}

impl ClusterSnapshot {
    /// 从 Redis 抓取全集群快照（仅节点发现数据 + metrics_port）
    pub async fn fetch(redis_url: &str, key: &str) -> Result<Self> {
        let client = redis::Client::open(redis_url)
            .with_context(|| format!("无法连接 Redis: {}", redis_url))?;
        let mut conn = client
            .get_multiplexed_tokio_connection()
            .await
            .with_context(|| format!("Redis 连接失败: {}", redis_url))?;

        // 读取节点地址表
        let addr_map: std::collections::HashMap<String, String> =
            conn.hgetall(key).await.with_context(|| {
                format!("HGETALL `{}` 失败", key)
            })?;

        let mut nodes = Vec::with_capacity(addr_map.len());

        for (name, addr) in addr_map {
            let alive_key = format!("{}:alive:{}", key, name);
            let ttl_secs: i64 = conn.ttl(&alive_key).await.unwrap_or(-2);
            let alive = ttl_secs != -2;

            let port_key = format!("{}:metrics_port:{}", key, name);
            let metrics_port: Option<u16> = conn
                .get::<_, Option<String>>(&port_key)
                .await
                .ok()
                .flatten()
                .and_then(|s| s.parse().ok());

            nodes.push(NodeInfo {
                name,
                addr,
                alive,
                ttl_secs,
                metrics_port,
                fetched_at: Utc::now(),
            });
        }

        nodes.sort_by(|a, b| a.name.cmp(&b.name));

        Ok(Self {
            nodes,
            fetched_at: Utc::now(),
            redis_key: key.to_string(),
        })
    }

    /// 读取单个节点的实时指标端口
    pub async fn get_metrics_port(redis_url: &str, key: &str, name: &str) -> Result<Option<u16>> {
        let client = redis::Client::open(redis_url)?;
        let mut conn = client.get_multiplexed_tokio_connection().await?;
        let port_key = format!("{}:metrics_port:{}", key, name);
        let val: Option<String> = conn.get(&port_key).await?;
        Ok(val.and_then(|s| s.parse::<u16>().ok()))
    }

    /// 读取单个节点的当前地址（HGET）
    pub async fn get_node_addr(redis_url: &str, key: &str, name: &str) -> Result<Option<String>> {
        let client = redis::Client::open(redis_url)?;
        let mut conn = client.get_multiplexed_tokio_connection().await?;
        let addr: Option<String> = conn.hget(key, name).await?;
        Ok(addr)
    }

    /// 写入节点地址（运维预配置场景：HSET key name addr）
    pub async fn set_node_addr(
        redis_url: &str,
        key: &str,
        name: &str,
        addr: &str,
    ) -> Result<()> {
        let client = redis::Client::open(redis_url)?;
        let mut conn = client.get_multiplexed_tokio_connection().await?;
        conn.hset::<_, _, _, ()>(key, name, addr).await?;
        Ok(())
    }

    /// 重命名节点并更新地址
    pub async fn rename_node(
        redis_url: &str,
        key: &str,
        old_name: &str,
        new_name: &str,
        addr: &str,
    ) -> Result<()> {
        let client = redis::Client::open(redis_url)?;
        let mut conn = client.get_multiplexed_tokio_connection().await?;
        conn.hdel::<_, _, ()>(key, old_name).await?;
        redis::pipe()
            .del(format!("{}:alive:{}", key, old_name))
            .del(format!("{}:metrics_port:{}", key, old_name))
            .query_async::<()>(&mut conn)
            .await
            .unwrap_or(());
        conn.hset::<_, _, _, ()>(key, new_name, addr).await?;
        Ok(())
    }

    /// 删除节点（从 Hash 中移除 + 清理 alive/metrics_port key）
    pub async fn remove_node(redis_url: &str, key: &str, name: &str) -> Result<()> {
        let client = redis::Client::open(redis_url)?;
        let mut conn = client.get_multiplexed_tokio_connection().await?;
        conn.hdel::<_, _, ()>(key, name).await?;
        let _: () = redis::pipe()
            .del(format!("{}:alive:{}", key, name))
            .del(format!("{}:metrics_port:{}", key, name))
            .query_async(&mut conn)
            .await
            .unwrap_or(());
        Ok(())
    }
}
