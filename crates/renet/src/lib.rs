//! # renet
//!
//! 一个仿照 [skynet](https://github.com/cloudwu/skynet) 设计的纯 Rust 轻量级游戏服务器框架。
//!
//! ## 核心概念
//!
//! - **Service（服务）**：最小执行单元，实现 [`Service`] trait，拥有独立消息队列
//! - **ServiceHandle**：服务的唯一 ID（u32），类似 skynet 的 handle
//! - **Message**：服务间通信的基本单元，包含 source/destination/session/type/data
//! - **Scheduler**：调度器，管理所有服务的生命周期和消息分发
//! - **Context**：服务上下文，提供 send/call/register_name 等 API
//! - **TimerWheel**：分层时间轮定时器，精度 10ms
//! - **GateService**：TCP 网关服务，管理客户端连接
//! - **ClusterService**：集群服务，管理多节点通信
//!
//! ## 快速开始
//!
//! ```rust,no_run
//! use renet::prelude::*;
//! use async_trait::async_trait;
//!
//! struct HelloService;
//!
//! #[async_trait]
//! impl Service for HelloService {
//!     async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
//!         println!("HelloService started, handle={}", ctx.handle());
//!         Ok(())
//!     }
//!
//!     async fn handle(&mut self, _ctx: &Context, msg: Message) -> CoreResult<()> {
//!         println!("received: {}", String::from_utf8_lossy(&msg.data));
//!         Ok(())
//!     }
//! }
//!
//! #[tokio::main]
//! async fn main() {
//!     let engine = Engine::new();
//!     let handle = engine.spawn(HelloService).unwrap();
//!     engine.send_text(handle, "hello world").unwrap();
//!     tokio::time::sleep(std::time::Duration::from_millis(100)).await;
//! }
//! ```

// Re-export 核心类型
pub use renet_core::{
    Context, CoreError, CoreResult, Message, MessageType, NodeMetrics, Registry, Scheduler,
    Service, ServiceHandle, ServiceSnapshot, SystemPayload,
};

// Re-export 定时器
pub use renet_timer::{TimerHandle, TimerWheel};

// Re-export socket
pub use renet_socket::{
    gate::{GateConfig, GateService},
    ConnId, SocketEvent, SocketManager,
};

// Re-export cluster
pub use renet_cluster::{
    ClusterConfig, ClusterMessage, ClusterNode, ClusterService,
    NodeDiscovery, StaticDiscovery,
};
#[cfg(feature = "redis-discovery")]
pub use renet_cluster::{RedisDiscovery, RedisDiscoveryConfig};

pub mod prelude {
    pub use renet_core::{
        Context, CoreError, CoreResult, Message, MessageType, NodeMetrics, Registry, Scheduler,
        Service, ServiceHandle,
    };
    pub use renet_timer::TimerWheel;
    pub use renet_socket::gate::{GateConfig, GateService};
    pub use renet_cluster::{ClusterConfig, ClusterNode, ClusterService, NodeDiscovery, StaticDiscovery};
    #[cfg(feature = "redis-discovery")]
    pub use renet_cluster::{RedisDiscovery, RedisDiscoveryConfig};
    pub use crate::Engine;
}

/// renet 引擎入口
///
/// 封装 Registry + Scheduler，提供简洁的服务管理 API。
pub struct Engine {
    registry: std::sync::Arc<Registry>,
    scheduler: Scheduler,
    metrics: Option<std::sync::Arc<NodeMetrics>>,
}

impl Engine {
    /// 创建新的引擎实例（不启用指标采集）
    pub fn new() -> Self {
        let registry = Registry::new();
        let scheduler = Scheduler::new(std::sync::Arc::clone(&registry));
        Self { registry, scheduler, metrics: None }
    }

    /// 创建启用指标采集的引擎实例。
    ///
    /// `enabled` 为初始采集开关；可在运行时通过 [`NodeMetrics::set_enabled`] 切换。
    pub fn new_with_metrics(enabled: bool) -> Self {
        let metrics = NodeMetrics::new(enabled);
        let registry = Registry::new_with_metrics(std::sync::Arc::clone(&metrics));
        let scheduler = Scheduler::new(std::sync::Arc::clone(&registry));
        Self { registry, scheduler, metrics: Some(metrics) }
    }

    /// 获取服务注册表（用于指标快照等）
    pub fn registry(&self) -> &std::sync::Arc<Registry> {
        &self.registry
    }

    /// 获取指标容器引用（若引擎以 `new_with_metrics` 创建则为 `Some`）
    pub fn metrics(&self) -> Option<&std::sync::Arc<NodeMetrics>> {
        self.metrics.as_ref()
    }

    /// 注册并启动一个服务，返回其 handle
    pub fn spawn(&self, service: impl Service) -> CoreResult<ServiceHandle> {
        self.scheduler.spawn_service(service)
    }

    /// 注册服务并绑定名字
    pub fn spawn_named(&self, name: &str, service: impl Service) -> CoreResult<ServiceHandle> {
        let handle = self.scheduler.spawn_service(service)?;
        self.registry.bind_name(handle, name)?;
        Ok(handle)
    }

    /// 向指定 handle 发送文本消息
    pub fn send_text(&self, destination: ServiceHandle, data: impl Into<bytes::Bytes>) -> CoreResult<()> {
        let msg = Message::new(0, destination, MessageType::Text, data);
        self.registry.send(msg)
    }

    /// 向指定名字的服务发送文本消息
    pub fn send_to(&self, name: &str, data: impl Into<bytes::Bytes>) -> CoreResult<()> {
        let msg = Message::new(0, 0, MessageType::Text, data);
        self.registry.send_by_name(name, msg)
    }

    /// 停止指定服务
    pub fn stop(&self, handle: ServiceHandle) -> CoreResult<()> {
        self.scheduler.stop_service(handle)
    }

    /// 获取调度器引用
    pub fn scheduler(&self) -> &Scheduler {
        &self.scheduler
    }

    /// 创建定时器（使用默认 10ms 精度）
    pub fn timer(&self) -> TimerWheel {
        TimerWheel::new(std::sync::Arc::clone(&self.registry))
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}