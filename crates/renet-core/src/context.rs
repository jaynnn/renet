use std::{
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    time::Duration,
};

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::{
    error::{CoreError, CoreResult},
    message::{Message, MessageType},
    registry::Registry,
    ServiceHandle,
};

/// 服务上下文，对应 skynet 的 `skynet_context`
///
/// 每个服务实例持有一个 `Context`，通过它可以：
/// - 获取自身 handle
/// - 向其他服务发送消息（send）
/// - 发起 RPC 调用（call）并等待响应
/// - 注册/查找服务名字
#[derive(Clone)]
pub struct Context {
    handle: ServiceHandle,
    registry: Arc<Registry>,
    session_counter: Arc<AtomicU32>,
    /// Response 专用接收通道（共享，call() 直接从这里读取响应）
    resp_rx: Arc<tokio::sync::Mutex<mpsc::Receiver<Message>>>,
}

impl Context {
    pub(crate) fn new(
        handle: ServiceHandle,
        registry: Arc<Registry>,
        resp_rx: mpsc::Receiver<Message>,
    ) -> Self {
        Self {
            handle,
            registry,
            session_counter: Arc::new(AtomicU32::new(1)),
            resp_rx: Arc::new(tokio::sync::Mutex::new(resp_rx)),
        }
    }

    pub fn handle(&self) -> ServiceHandle {
        self.handle
    }

    /// 向目标服务发送一条 fire-and-forget 消息
    pub fn send(
        &self,
        destination: ServiceHandle,
        msg_type: MessageType,
        data: impl Into<Bytes>,
    ) -> CoreResult<()> {
        let msg = Message::new(self.handle, destination, msg_type, data);
        self.registry.send(msg)
    }

    /// 向目标服务发送文本消息
    pub fn send_text(&self, destination: ServiceHandle, data: impl Into<Bytes>) -> CoreResult<()> {
        self.send(destination, MessageType::Text, data)
    }

    /// 通过名字向目标服务发送消息
    pub fn send_to(
        &self,
        name: &str,
        msg_type: MessageType,
        data: impl Into<Bytes>,
    ) -> CoreResult<()> {
        let msg = Message::new(self.handle, 0, msg_type, data);
        self.registry.send_by_name(name, msg)
    }

    /// 发起 RPC 调用，等待目标服务回复（带超时）
    ///
    /// 对应 skynet.call。
    /// 实现：发送带 session 的请求，然后直接从 resp_rx 读取对应 session 的响应。
    pub async fn call(
        &self,
        destination: ServiceHandle,
        data: impl Into<Bytes>,
        timeout: Duration,
    ) -> CoreResult<Bytes> {
        let session = self.session_counter.fetch_add(1, Ordering::Relaxed);

        let msg = Message::request(self.handle, destination, session, data);
        self.registry.send(msg)?;

        // 直接从 resp_rx 读取响应（可能有多个响应乱序到达，需要匹配 session）
        let deadline = tokio::time::Instant::now() + timeout;
        let mut pending_others: Vec<Message> = Vec::new();

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                // 把暂存的其他响应放回（通过重新发送给自己）
                for m in pending_others {
                    let _ = self.registry.send(m);
                }
                return Err(CoreError::RpcTimeout(session));
            }

            let mut rx = self.resp_rx.lock().await;
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Some(resp)) => {
                    if resp.session == session {
                        // 把暂存的其他响应放回
                        drop(rx);
                        for m in pending_others {
                            let _ = self.registry.send(m);
                        }
                        return if resp.msg_type == MessageType::Error {
                            Err(CoreError::Other(anyhow::anyhow!(
                                String::from_utf8_lossy(&resp.data).into_owned()
                            )))
                        } else {
                            Ok(resp.data)
                        };
                    } else {
                        // 不是我们等待的 session，暂存
                        pending_others.push(resp);
                    }
                }
                Ok(None) => {
                    return Err(CoreError::ChannelClosed);
                }
                Err(_) => {
                    drop(rx);
                    for m in pending_others {
                        let _ = self.registry.send(m);
                    }
                    return Err(CoreError::RpcTimeout(session));
                }
            }
        }
    }

    /// 回复一个 RPC 请求
    pub fn ret(&self, msg: &Message, data: impl Into<Bytes>) -> CoreResult<()> {
        let resp = Message::response(self.handle, msg.source, msg.session, data);
        self.registry.send(resp)
    }

    /// 回复一个 RPC 错误
    pub fn ret_error(&self, msg: &Message, err: impl Into<Bytes>) -> CoreResult<()> {
        let resp = Message::error(self.handle, msg.source, msg.session, err);
        self.registry.send(resp)
    }

    /// 为本服务注册名字
    pub fn register_name(&self, name: &str) -> CoreResult<()> {
        self.registry.bind_name(self.handle, name)
    }

    /// 通过名字查找 handle
    pub fn lookup(&self, name: &str) -> CoreResult<ServiceHandle> {
        self.registry.lookup(name)
    }

    /// 获取注册表引用
    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }
}
