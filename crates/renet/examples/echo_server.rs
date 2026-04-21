//! echo_server 示例
//!
//! 演示 GateService + 业务服务的组合：
//! - GateService 监听 TCP 8888 端口
//! - EchoService 接收 Socket 事件，将收到的数据原样回写给客户端
//!
//! 运行：cargo run --example echo_server -p renet
//! 测试：telnet 127.0.0.1 8888  或  nc 127.0.0.1 8888

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use renet::prelude::*;
use renet::{ConnId, GateConfig, GateService, SocketEvent, SocketManager};
use tracing::info;

// ── Echo 业务服务 ─────────────────────────────────────────────────────────────

struct EchoService {
    socket_mgr: Option<Arc<SocketManager>>,
}

impl EchoService {
    fn new() -> Self {
        Self { socket_mgr: None }
    }
}

#[async_trait]
impl Service for EchoService {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        info!("EchoService started (handle={})", ctx.handle());

        // 创建 SocketManager，监听 8888 端口，事件发给自身
        let mgr = SocketManager::new(ctx.registry().clone());
        self.socket_mgr = Some(Arc::clone(&mgr));

        let handle = ctx.handle();
        tokio::spawn(async move {
            if let Err(e) = mgr.listen("0.0.0.0:8888", handle).await {
                tracing::warn!("EchoService listen error: {}", e);
            }
        });

        info!("EchoService listening on 0.0.0.0:8888");
        Ok(())
    }

    async fn handle(&mut self, _ctx: &Context, msg: Message) -> CoreResult<()> {
        if msg.msg_type != MessageType::Socket {
            return Ok(());
        }

        let Some(event) = SocketEvent::from_bytes(&msg.data) else {
            return Ok(());
        };

        match event {
            SocketEvent::Connected { conn_id, ref addr } => {
                info!("client connected: conn_id={} addr={}", conn_id, addr);
                if let Some(mgr) = &self.socket_mgr {
                    mgr.send(conn_id, "Welcome to renet echo server!\n".into()).await;
                }
            }
            SocketEvent::Data { conn_id, ref data } => {
                info!("echo {} bytes from conn {}", data.len(), conn_id);
                if let Some(mgr) = &self.socket_mgr {
                    mgr.send(conn_id, bytes::Bytes::copy_from_slice(data)).await;
                }
            }
            SocketEvent::Disconnected { conn_id } => {
                info!("client disconnected: conn_id={}", conn_id);
            }
            SocketEvent::Error { conn_id, ref msg } => {
                tracing::warn!("conn {} error: {}", conn_id, msg);
            }
        }
        Ok(())
    }
}

// ── main ─────────────────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter("info")
        .init();

    let engine = Engine::new();
    let _echo_handle = engine.spawn(EchoService::new())?;

    info!("echo server running on 0.0.0.0:8888, press Ctrl+C to stop");
    tokio::signal::ctrl_c().await?;
    info!("shutting down");
    Ok(())
}
