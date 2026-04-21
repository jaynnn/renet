use async_trait::async_trait;

use crate::{context::Context, error::CoreResult, message::Message};

/// Service trait —— 用户实现此 trait 来定义服务逻辑
///
/// 对应 skynet 中的 `skynet_module`，每个服务实例拥有独立的消息队列，
/// 由调度器驱动，在工作线程上顺序处理消息（同一时刻只有一个线程处理同一服务）。
///
/// # 示例
/// ```rust,no_run
/// use renet_core::{Service, Context, Message, CoreResult};
/// use async_trait::async_trait;
///
/// struct PingService;
///
/// #[async_trait]
/// impl Service for PingService {
///     async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
///         println!("PingService started, handle={}", ctx.handle());
///         Ok(())
///     }
///
///     async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
///         println!("received: {:?}", msg.data);
///         Ok(())
///     }
/// }
/// ```
#[async_trait]
pub trait Service: Send + 'static {
    /// 服务初始化，在第一条消息到来之前调用一次
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        let _ = ctx;
        Ok(())
    }

    /// 处理一条消息（核心回调）
    async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()>;

    /// 服务关闭时调用（可选）
    async fn shutdown(&mut self, ctx: &Context) {
        let _ = ctx;
    }
}
