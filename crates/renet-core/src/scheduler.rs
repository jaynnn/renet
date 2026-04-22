use std::sync::Arc;

use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use crate::{
    context::Context,
    error::CoreResult,
    message::{Message, MessageType},
    registry::Registry,
    service::Service,
    ServiceHandle,
};

/// 全局调度器
///
/// 每个服务有两个通道：
/// - 普通消息通道（msg_rx）：Text/Socket/Timer/System 等，由消息循环处理
/// - Response 专用通道（resp_rx）：由 Context::call() 直接读取，不经过消息循环
///
/// 这样 call() 在 handle() 内部 await 时不会死锁。
pub struct Scheduler {
    registry: Arc<Registry>,
}

impl Scheduler {
    pub fn new(registry: Arc<Registry>) -> Self {
        Self { registry }
    }

    /// 注册并启动一个服务，返回其 handle
    pub fn spawn_service(&self, service: impl Service) -> CoreResult<ServiceHandle> {
        let (msg_tx, msg_rx) = mpsc::channel::<Message>(4096);
        let (resp_tx, resp_rx) = mpsc::channel::<Message>(1024);

        let handle = self.registry.register_async(msg_tx, resp_tx);
        let ctx = Context::new(handle, Arc::clone(&self.registry), resp_rx);

        info!("scheduler: spawning service handle={}", handle);
        tokio::spawn(async move {
            Self::service_loop(handle, service, ctx, msg_rx).await;
        });

        Ok(handle)
    }

    /// 服务主循环（只处理普通消息，Response 由 call() 直接消费）
    async fn service_loop(
        handle: ServiceHandle,
        mut service: impl Service,
        ctx: Context,
        mut msg_rx: mpsc::Receiver<Message>,
    ) {
        // 获取 metrics 引用（Arc clone 一次，避免每次消息都走 registry 查找）
        let metrics = ctx.registry().metrics().cloned();

        if let Err(e) = service.init(&ctx).await {
            error!("service {} init error: {}", handle, e);
            return;
        }
        debug!("service {} initialized", handle);

        while let Some(msg) = msg_rx.recv().await {
            if msg.msg_type == MessageType::System {
                debug!("service {} received stop signal", handle);
                service.shutdown(&ctx).await;
                break;
            }
            match service.handle(&ctx, msg).await {
                Ok(()) => {
                    if let Some(m) = &metrics {
                        m.record_processed(handle);
                    }
                }
                Err(e) => {
                    warn!("service {} handle error: {}", handle, e);
                    if let Some(m) = &metrics {
                        m.record_error(handle);
                    }
                }
            }
        }

        ctx.registry().unregister(handle);
        debug!("service {} stopped", handle);
    }

    /// 向指定服务发送停止信号
    pub fn stop_service(&self, handle: ServiceHandle) -> CoreResult<()> {
        use crate::message::SystemPayload;
        let msg = Message::system(handle, SystemPayload::Stop);
        self.registry.send(msg)
    }

    /// 获取注册表引用
    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }
}
