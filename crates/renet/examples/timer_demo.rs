//! timer_demo 示例
//!
//! 演示时间轮定时器的使用：
//! - 一次性定时器（timeout）
//! - 重复定时器（interval）
//! - 取消定时器（cancel）
//!
//! 运行：cargo run --example timer_demo -p renet

use std::time::Duration;

use async_trait::async_trait;
use renet::prelude::*;
use renet::TimerWheel;
use tracing::info;

// session ID 常量，用于区分不同定时器
const SESSION_ONCE: u32 = 1;
const SESSION_REPEAT: u32 = 2;

struct TimerService {
    timer: Option<TimerWheel>,
    repeat_handle: Option<renet::TimerHandle>,
    repeat_count: u32,
}

impl TimerService {
    fn new() -> Self {
        Self {
            timer: None,
            repeat_handle: None,
            repeat_count: 0,
        }
    }
}

#[async_trait]
impl Service for TimerService {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        info!("TimerService started (handle={})", ctx.handle());

        // 创建时间轮并启动
        let wheel = TimerWheel::new(ctx.registry().clone());
        wheel.start();

        let handle = ctx.handle();

        // 注册一次性定时器：500ms 后触发
        wheel.timeout(handle, Duration::from_millis(500), SESSION_ONCE);
        info!("registered one-shot timer (500ms)");

        // 注册重复定时器：每 300ms 触发一次
        let repeat_id = wheel.interval(handle, Duration::from_millis(300), SESSION_REPEAT);
        info!("registered interval timer (300ms), id={}", repeat_id);

        self.repeat_handle = Some(repeat_id);
        self.timer = Some(wheel);
        Ok(())
    }

    async fn handle(&mut self, _ctx: &Context, msg: Message) -> CoreResult<()> {
        if msg.msg_type != MessageType::Timer {
            return Ok(());
        }

        match msg.session {
            SESSION_ONCE => {
                info!("⏰ one-shot timer fired!");
            }
            SESSION_REPEAT => {
                self.repeat_count += 1;
                info!("🔁 interval timer fired! count={}", self.repeat_count);

                // 触发 3 次后取消
                if self.repeat_count >= 3 {
                    if let (Some(wheel), Some(id)) = (&self.timer, self.repeat_handle) {
                        wheel.cancel(id);
                        info!("interval timer cancelled after {} fires", self.repeat_count);
                    }
                }
            }
            _ => {
                info!("unknown timer session={}", msg.session);
            }
        }
        Ok(())
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter("info")
        .init();

    let engine = Engine::new();
    let _handle = engine.spawn(TimerService::new())?;

    // 等待足够时间让定时器触发
    tokio::time::sleep(Duration::from_secs(2)).await;
    info!("timer_demo done");
    Ok(())
}
