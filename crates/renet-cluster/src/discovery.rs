//! 节点发现 trait 及内置实现
//!
//! 通过实现 [`NodeDiscovery`] trait，可以将节点列表接入任意外部数据源，
//! 例如 Redis、etcd、Consul、数据库等。
//!
//! # 自定义发现示例（Redis）
//!
//! ```rust,no_run
//! use async_trait::async_trait;
//! use renet_cluster::{ClusterNode, NodeDiscovery};
//!
//! struct RedisDiscovery {
//!     url: String,
//!     /// Redis Hash key，结构：node_id -> "host:port"
//!     key: String,
//! }
//!
//! #[async_trait]
//! impl NodeDiscovery for RedisDiscovery {
//!     async fn resolve(&self) -> anyhow::Result<Vec<ClusterNode>> {
//!         // 1. 建立 Redis 连接（建议在 RedisDiscovery 内维护连接池）
//!         // 2. HGETALL key  =>  [("1", "127.0.0.1:9001"), ("2", "127.0.0.1:9002"), ...]
//!         // 3. 解析为 Vec<ClusterNode>
//!         todo!()
//!     }
//! }
//! ```

use anyhow::Result;
use async_trait::async_trait;

use crate::cluster::ClusterNode;

/// 节点发现策略 trait
///
/// 实现此 trait 以对接外部服务发现系统（Redis、etcd、Consul、数据库等）。
///
/// ## 约定
///
/// - 返回列表**不应包含本节点自身**（由调用方按 `node_id` 过滤兜底）。
/// - 实现者应自行处理网络超时，避免 `resolve` 长时间阻塞。
/// - [`ClusterService`] 在初始化时调用一次，此后按 `discovery_interval`
///   周期刷新；刷新失败会按指数退避重试并写 `warn/error` 日志。
///
/// [`ClusterService`]: crate::cluster::ClusterService
#[async_trait]
pub trait NodeDiscovery: Send + Sync + 'static {
    /// 将本节点注册到发现服务（可选，默认为空操作）。
    ///
    /// 在 `ClusterService::init` 时调用一次，此后在每次周期刷新任务中重复调用，
    /// 以实现心跳续租语义。
    async fn register(&self, _self_node: &ClusterNode) -> Result<()> {
        Ok(())
    }

    /// 解析并返回当前可用的对端节点列表。
    ///
    /// 每次调用均可返回不同的节点列表（新增/消失节点由框架增量处理）。
    async fn resolve(&self) -> Result<Vec<ClusterNode>>;
}

/// 静态节点发现 —— 直接使用固定的节点列表（适合配置文件场景）
///
/// 每次 [`resolve`](NodeDiscovery::resolve) 均返回同一份列表，不依赖任何外部数据源。
pub struct StaticDiscovery {
    peers: Vec<ClusterNode>,
}

impl StaticDiscovery {
    /// 用固定的节点列表创建静态发现实例。
    pub fn new(peers: Vec<ClusterNode>) -> Self {
        Self { peers }
    }
}

#[async_trait]
impl NodeDiscovery for StaticDiscovery {
    async fn resolve(&self) -> Result<Vec<ClusterNode>> {
        Ok(self.peers.clone())
    }
}

/// `Box<dyn NodeDiscovery>` 自动转发，方便在运行时多态组合。
#[async_trait]
impl NodeDiscovery for Box<dyn NodeDiscovery> {
    async fn register(&self, self_node: &ClusterNode) -> Result<()> {
        (**self).register(self_node).await
    }
    async fn resolve(&self) -> Result<Vec<ClusterNode>> {
        (**self).resolve().await
    }
}
