//! ping_pong 示例
//!
//! 演示两个服务之间互发消息（fire-and-forget）以及 RPC call/response。
//!
//! 运行：cargo run --example ping_pong -p renet

use std::time::Duration;

use async_trait::async_trait;
use renet::prelude::*;
use tracing::info;

// ── Ping 服务 ────────────────────────────────────────────────────────────────

struct PingService {
    pong_handle: ServiceHandle,
    count: u32,
}

#[async_trait]
impl Service for PingService {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        info!("PingService started (handle={})", ctx.handle());
        // 发送第一条 ping
        ctx.send_text(self.pong_handle, "ping")?;
        Ok(())
    }

    async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
        let text = String::from_utf8_lossy(&msg.data);
        info!("Ping received: '{}' (count={})", text, self.count);
        self.count += 1;

        if self.count < 5 {
            // 继续 ping
            ctx.send_text(self.pong_handle, "ping")?;
        } else {
            // 发起 RPC call，等待 pong 回复
            info!("Ping: sending RPC call...");
            let reply = ctx
                .call(self.pong_handle, "rpc-ping", Duration::from_secs(2))
                .await?;
            info!("Ping: RPC reply = '{}'", String::from_utf8_lossy(&reply));
        }
        Ok(())
    }
}

// ── Pong 服务 ────────────────────────────────────────────────────────────────

struct PongService;

#[async_trait]
impl Service for PongService {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        info!("PongService started (handle={})", ctx.handle());
        Ok(())
    }

    async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
        let text = String::from_utf8_lossy(&msg.data);
        info!("Pong received: '{}'", text);

        if msg.session != 0 {
            // RPC 请求，回复
            ctx.ret(&msg, "rpc-pong")?;
        } else {
            // 普通消息，回复 pong
            ctx.send_text(msg.source, "pong")?;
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

    // 先注册 Pong 服务
    let pong_handle = engine.spawn(PongService)?;
    info!("pong_handle = {}", pong_handle);

    // 再注册 Ping 服务，传入 pong_handle
    let ping_handle = engine.spawn(PingService {
        pong_handle,
        count: 0,
    })?;
    info!("ping_handle = {}", ping_handle);

    // 等待消息处理完成
    tokio::time::sleep(Duration::from_secs(2)).await;
    info!("ping_pong example done");
    Ok(())
}
