use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc,
};

use dashmap::DashMap;
use tokio::sync::mpsc;

use crate::{
    error::{CoreError, CoreResult},
    message::{Message, MessageType},
    ServiceHandle,
};

/// 服务入口：持有该服务消息队列的发送端
#[derive(Clone)]
pub struct ServiceEntry {
    /// 服务 handle
    pub handle: ServiceHandle,
    /// 普通消息通道（Text/Socket/Timer/System/Cluster 等）
    pub tx: mpsc::Sender<Message>,
    /// Response/Error 专用通道（直接唤醒 RPC 等待者，不经过消息循环）
    pub resp_tx: mpsc::Sender<Message>,
}

/// 服务注册表，对应 skynet 的 handle_storage
pub struct Registry {
    next_handle: AtomicU32,
    handles: DashMap<ServiceHandle, ServiceEntry>,
    names: DashMap<String, ServiceHandle>,
}

impl Registry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            next_handle: AtomicU32::new(1),
            handles: DashMap::new(),
            names: DashMap::new(),
        })
    }

    /// 注册服务，返回 handle
    pub fn register_async(
        &self,
        tx: mpsc::Sender<Message>,
        resp_tx: mpsc::Sender<Message>,
    ) -> ServiceHandle {
        let handle = self.next_handle.fetch_add(1, Ordering::Relaxed);
        self.handles.insert(handle, ServiceEntry { handle, tx, resp_tx });
        handle
    }

    /// 为已注册的 handle 绑定名字
    pub fn bind_name(&self, handle: ServiceHandle, name: &str) -> CoreResult<()> {
        if self.names.contains_key(name) {
            return Err(CoreError::NameAlreadyExists(name.to_string()));
        }
        if !self.handles.contains_key(&handle) {
            return Err(CoreError::ServiceNotFound(handle));
        }
        self.names.insert(name.to_string(), handle);
        Ok(())
    }

    pub fn get(&self, handle: ServiceHandle) -> CoreResult<ServiceEntry> {
        self.handles
            .get(&handle)
            .map(|e| e.clone())
            .ok_or(CoreError::ServiceNotFound(handle))
    }

    pub fn lookup(&self, name: &str) -> CoreResult<ServiceHandle> {
        self.names
            .get(name)
            .map(|h| *h)
            .ok_or_else(|| CoreError::NameNotFound(name.to_string()))
    }

    pub fn get_by_name(&self, name: &str) -> CoreResult<ServiceEntry> {
        let handle = self.lookup(name)?;
        self.get(handle)
    }

    pub fn unregister(&self, handle: ServiceHandle) {
        self.handles.remove(&handle);
        self.names.retain(|_, v| *v != handle);
    }

    /// 投递消息：Response/Error 走专用通道，其他走普通通道
    pub fn send(&self, msg: Message) -> CoreResult<()> {
        let entry = self.get(msg.destination)?;
        let is_response = matches!(msg.msg_type, MessageType::Response | MessageType::Error);
        if is_response {
            entry.resp_tx.try_send(msg).map_err(|_| CoreError::SendFailed(entry.handle))
        } else {
            entry.tx.try_send(msg).map_err(|_| CoreError::SendFailed(entry.handle))
        }
    }

    pub fn send_by_name(&self, name: &str, msg: Message) -> CoreResult<()> {
        let entry = self.get_by_name(name)?;
        let is_response = matches!(msg.msg_type, MessageType::Response | MessageType::Error);
        if is_response {
            entry.resp_tx.try_send(msg).map_err(|_| CoreError::SendFailed(entry.handle))
        } else {
            entry.tx.try_send(msg).map_err(|_| CoreError::SendFailed(entry.handle))
        }
    }

    pub fn len(&self) -> usize {
        self.handles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            next_handle: AtomicU32::new(1),
            handles: DashMap::new(),
            names: DashMap::new(),
        }
    }
}
