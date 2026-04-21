//! Socket 连接管理器
//!
//! 对应 skynet 的 socket 线程，负责：
//! - 管理所有 TCP 连接（accept / read / write / close）
//! - 将网络事件序列化为消息，投递给注册的服务

use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};

use bytes::{Bytes, BytesMut};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tracing::{debug, error, info, warn};

use renet_core::{Message, MessageType, Registry, ServiceHandle};

/// 连接 ID（全局唯一）
pub type ConnId = u32;

/// Socket 事件，序列化后作为 MessageType::Socket 消息的 data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SocketEvent {
    /// 新连接建立
    Connected {
        conn_id: ConnId,
        addr: String,
    },
    /// 收到数据
    Data {
        conn_id: ConnId,
        data: Vec<u8>,
    },
    /// 连接断开
    Disconnected {
        conn_id: ConnId,
    },
    /// 连接错误
    Error {
        conn_id: ConnId,
        msg: String,
    },
}

impl SocketEvent {
    pub fn to_bytes(&self) -> Bytes {
        serde_json::to_vec(self)
            .unwrap_or_default()
            .into()
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        serde_json::from_slice(b).ok()
    }
}

/// 连接写端命令
enum WriteCmd {
    Send(Bytes),
    Close,
}

/// 单个连接的控制句柄
struct ConnHandle {
    write_tx: mpsc::Sender<WriteCmd>,
    #[allow(dead_code)]
    addr: SocketAddr,
}

/// Socket 管理器
///
/// 负责监听 TCP 端口，管理所有连接，将事件投递给指定服务。
pub struct SocketManager {
    registry: Arc<Registry>,
    next_conn_id: AtomicU32,
    conns: Arc<DashMap<ConnId, ConnHandle>>,
}

impl SocketManager {
    pub fn new(registry: Arc<Registry>) -> Arc<Self> {
        Arc::new(Self {
            registry,
            next_conn_id: AtomicU32::new(1),
            conns: Arc::new(DashMap::new()),
        })
    }

    /// 开始监听，将事件投递给 `notify_handle` 服务
    pub async fn listen(
        self: Arc<Self>,
        addr: &str,
        notify_handle: ServiceHandle,
    ) -> anyhow::Result<()> {
        let listener = TcpListener::bind(addr).await?;
        info!("socket manager listening on {}", addr);

        loop {
            match listener.accept().await {
                Ok((stream, peer_addr)) => {
                    let conn_id = self.next_conn_id.fetch_add(1, Ordering::Relaxed);
                    debug!("new connection: conn_id={} addr={}", conn_id, peer_addr);
                    self.clone()
                        .handle_connection(conn_id, stream, peer_addr, notify_handle);
                }
                Err(e) => {
                    error!("accept error: {}", e);
                }
            }
        }
    }

    /// 处理单个连接
    fn handle_connection(
        self: Arc<Self>,
        conn_id: ConnId,
        stream: TcpStream,
        addr: SocketAddr,
        notify_handle: ServiceHandle,
    ) {
        let (write_tx, mut write_rx) = mpsc::channel::<WriteCmd>(256);
        self.conns.insert(conn_id, ConnHandle { write_tx, addr });

        let registry = Arc::clone(&self.registry);
        let conns = Arc::clone(&self.conns);

        tokio::spawn(async move {
            let (mut reader, mut writer) = stream.into_split();

            // 通知：连接建立
            Self::notify(
                &registry,
                notify_handle,
                SocketEvent::Connected {
                    conn_id,
                    addr: addr.to_string(),
                },
            );

            let registry_r = Arc::clone(&registry);
            let conns_r = Arc::clone(&conns);

            // 读任务
            let read_task = tokio::spawn(async move {
                let mut buf = BytesMut::with_capacity(4096);
                loop {
                    buf.reserve(4096);
                    match reader.read_buf(&mut buf).await {
                        Ok(0) => {
                            // 连接关闭
                            debug!("conn {} closed by peer", conn_id);
                            Self::notify(
                                &registry_r,
                                notify_handle,
                                SocketEvent::Disconnected { conn_id },
                            );
                            conns_r.remove(&conn_id);
                            break;
                        }
                        Ok(_) => {
                            let data = buf.split().freeze();
                            Self::notify(
                                &registry_r,
                                notify_handle,
                                SocketEvent::Data {
                                    conn_id,
                                    data: data.to_vec(),
                                },
                            );
                        }
                        Err(e) => {
                            warn!("conn {} read error: {}", conn_id, e);
                            Self::notify(
                                &registry_r,
                                notify_handle,
                                SocketEvent::Error {
                                    conn_id,
                                    msg: e.to_string(),
                                },
                            );
                            conns_r.remove(&conn_id);
                            break;
                        }
                    }
                }
            });

            // 写任务
            while let Some(cmd) = write_rx.recv().await {
                match cmd {
                    WriteCmd::Send(data) => {
                        if let Err(e) = writer.write_all(&data).await {
                            warn!("conn {} write error: {}", conn_id, e);
                            break;
                        }
                    }
                    WriteCmd::Close => {
                        let _ = writer.shutdown().await;
                        break;
                    }
                }
            }

            read_task.abort();
        });
    }

    /// 向连接发送数据
    pub async fn send(&self, conn_id: ConnId, data: Bytes) -> bool {
        if let Some(conn) = self.conns.get(&conn_id) {
            conn.write_tx.send(WriteCmd::Send(data)).await.is_ok()
        } else {
            false
        }
    }

    /// 关闭连接
    pub async fn close(&self, conn_id: ConnId) {
        if let Some(conn) = self.conns.get(&conn_id) {
            let _ = conn.write_tx.send(WriteCmd::Close).await;
        }
        self.conns.remove(&conn_id);
    }

    /// 返回当前连接数
    pub fn conn_count(&self) -> usize {
        self.conns.len()
    }

    /// 内部：向服务发送 Socket 事件消息
    fn notify(registry: &Arc<Registry>, target: ServiceHandle, event: SocketEvent) {
        let msg = Message::new(0, target, MessageType::Socket, event.to_bytes());
        if let Err(e) = registry.send(msg) {
            debug!("socket notify error: {}", e);
        }
    }
}
