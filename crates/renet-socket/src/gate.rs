//! Gate 服务
//!
//! 对应 skynet 的 `gate` 服务，作为一个 `Service` 实现：
//! - 监听 TCP 端口，接收客户端连接
//! - 将 Socket 事件（连接/数据/断开）转发给业务服务（agent handle）
//! - 提供向客户端发送数据的接口

use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use tracing::{debug, info, warn};

use renet_core::{Context, CoreResult, Message, MessageType, Service, ServiceHandle};

use crate::socket_mgr::{ConnId, SocketEvent, SocketManager};

/// Gate 服务配置
pub struct GateConfig {
    /// 监听地址，如 "0.0.0.0:8888"
    pub listen_addr: String,
    /// 收到 socket 事件后转发给哪个服务（业务服务 handle）
    /// 若为 0，则转发给自身（由子类覆盖 handle 处理）
    pub agent_handle: ServiceHandle,
}

/// Gate 服务
///
/// 启动后自动监听 TCP 端口，将 SocketEvent 消息转发给 agent_handle。
///
/// # 示例
/// ```rust,no_run
/// use renet_socket::GateService;
/// use renet_socket::gate::GateConfig;
///
/// let gate = GateService::new(GateConfig {
///     listen_addr: "0.0.0.0:8888".to_string(),
///     agent_handle: 0, // 由 init 后设置
/// });
/// ```
pub struct GateService {
    config: GateConfig,
    socket_mgr: Option<Arc<SocketManager>>,
}

impl GateService {
    pub fn new(config: GateConfig) -> Self {
        Self {
            config,
            socket_mgr: None,
        }
    }

    /// 向指定连接发送数据
    pub async fn send_to_conn(&self, conn_id: ConnId, data: Bytes) -> bool {
        if let Some(mgr) = &self.socket_mgr {
            mgr.send(conn_id, data).await
        } else {
            false
        }
    }

    /// 关闭指定连接
    pub async fn close_conn(&self, conn_id: ConnId) {
        if let Some(mgr) = &self.socket_mgr {
            mgr.close(conn_id).await;
        }
    }
}

#[async_trait]
impl Service for GateService {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        let registry = ctx.registry().clone();
        let mgr = SocketManager::new(registry);
        self.socket_mgr = Some(Arc::clone(&mgr));

        let addr = self.config.listen_addr.clone();
        // agent_handle 为 0 时，事件发给自身
        let notify = if self.config.agent_handle == 0 {
            ctx.handle()
        } else {
            self.config.agent_handle
        };

        info!("GateService starting on {}", addr);

        tokio::spawn(async move {
            if let Err(e) = mgr.listen(&addr, notify).await {
                warn!("GateService listen error: {}", e);
            }
        });

        Ok(())
    }

    async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
        match msg.msg_type {
            MessageType::Socket => {
                if let Some(event) = SocketEvent::from_bytes(&msg.data) {
                    self.on_socket_event(ctx, event).await?;
                } else {
                    warn!("GateService: failed to parse SocketEvent");
                }
            }
            _ => {
                debug!("GateService: unhandled message type {:?}", msg.msg_type);
            }
        }
        Ok(())
    }

    async fn shutdown(&mut self, _ctx: &Context) {
        info!("GateService shutting down");
        self.socket_mgr = None;
    }
}

impl GateService {
    /// 处理 socket 事件（可被子类型覆盖逻辑）
    async fn on_socket_event(&mut self, ctx: &Context, event: SocketEvent) -> CoreResult<()> {
        match &event {
            SocketEvent::Connected { conn_id, addr } => {
                info!("client connected: conn_id={} addr={}", conn_id, addr);
            }
            SocketEvent::Data { conn_id, data } => {
                debug!("data from conn {}: {} bytes", conn_id, data.len());
                // 默认行为：将数据原样转发给 agent_handle（若已设置）
                if self.config.agent_handle != 0 {
                    let fwd = Message::new(
                        ctx.handle(),
                        self.config.agent_handle,
                        MessageType::Socket,
                        event.to_bytes(),
                    );
                    ctx.registry().send(fwd)?;
                }
            }
            SocketEvent::Disconnected { conn_id } => {
                info!("client disconnected: conn_id={}", conn_id);
            }
            SocketEvent::Error { conn_id, msg } => {
                warn!("conn {} error: {}", conn_id, msg);
            }
        }
        Ok(())
    }
}
