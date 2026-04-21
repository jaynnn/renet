//! 集群节点管理
//!
//! 对应 skynet 的 cluster 模块：
//! - 每个节点有唯一 node_id
//! - 节点间通过 TCP 长连接通信
//! - ClusterService 作为一个 Service 运行，负责路由跨节点消息

use std::sync::Arc;

use async_trait::async_trait;
use bytes::BytesMut;
use dashmap::DashMap;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tracing::{debug, error, info, warn};

use renet_core::{Context, CoreResult, Message, MessageType, Registry, Service, ServiceHandle};

use crate::proto::ClusterMessage;

/// 集群节点信息
#[derive(Debug, Clone)]
pub struct ClusterNode {
    pub node_id: u32,
    pub addr: String,
}

/// 集群配置
pub struct ClusterConfig {
    /// 本节点 ID
    pub node_id: u32,
    /// 本节点监听地址
    pub listen_addr: String,
    /// 已知的其他节点列表
    pub peers: Vec<ClusterNode>,
}

/// 向远端节点发送消息的通道
type NodeSender = mpsc::Sender<ClusterMessage>;

/// 集群服务
///
/// 作为一个 Service 运行，负责：
/// 1. 监听来自其他节点的连接
/// 2. 维护到其他节点的出站连接
/// 3. 将收到的跨节点消息路由到本地服务
/// 4. 提供 `send_to_node` 接口供其他服务调用
pub struct ClusterService {
    config: ClusterConfig,
    /// node_id -> 发送通道
    node_senders: Arc<DashMap<u32, NodeSender>>,
}

impl ClusterService {
    pub fn new(config: ClusterConfig) -> Self {
        Self {
            config,
            node_senders: Arc::new(DashMap::new()),
        }
    }

    /// 向指定节点的指定服务发送消息
    pub async fn send_to_node(
        &self,
        dst_node: u32,
        dst_handle: ServiceHandle,
        src_handle: ServiceHandle,
        session: u32,
        msg_type: u8,
        data: Vec<u8>,
    ) -> bool {
        if let Some(tx) = self.node_senders.get(&dst_node) {
            let msg = ClusterMessage {
                src_node: self.config.node_id,
                dst_node,
                dst_handle,
                src_handle,
                session,
                msg_type,
                data,
            };
            tx.send(msg).await.is_ok()
        } else {
            warn!("cluster: no connection to node {}", dst_node);
            false
        }
    }

    /// 启动监听任务
    fn start_listener(
        &self,
        registry: Arc<Registry>,
        node_senders: Arc<DashMap<u32, NodeSender>>,
    ) {
        let addr = self.config.listen_addr.clone();
        let node_id = self.config.node_id;

        tokio::spawn(async move {
            match TcpListener::bind(&addr).await {
                Ok(listener) => {
                    info!("cluster node {} listening on {}", node_id, addr);
                    loop {
                        match listener.accept().await {
                            Ok((stream, peer)) => {
                                debug!("cluster: incoming connection from {}", peer);
                                let reg = Arc::clone(&registry);
                                let senders = Arc::clone(&node_senders);
                                tokio::spawn(async move {
                                    Self::handle_inbound(stream, reg, senders).await;
                                });
                            }
                            Err(e) => error!("cluster accept error: {}", e),
                        }
                    }
                }
                Err(e) => error!("cluster listen error on {}: {}", addr, e),
            }
        });
    }

    /// 处理入站连接（接收远端节点发来的消息，路由到本地服务）
    async fn handle_inbound(
        mut stream: TcpStream,
        registry: Arc<Registry>,
        _node_senders: Arc<DashMap<u32, NodeSender>>,
    ) {
        let mut buf = BytesMut::with_capacity(4096);
        loop {
            match stream.read_buf(&mut buf).await {
                Ok(0) => {
                    debug!("cluster: inbound connection closed");
                    break;
                }
                Ok(_) => {
                    loop {
                        match ClusterMessage::decode(&mut buf) {
                            Ok(Some(cm)) => {
                                Self::dispatch_cluster_msg(&registry, cm);
                            }
                            Ok(None) => break, // 数据不足，等待更多
                            Err(e) => {
                                warn!("cluster decode error: {}", e);
                                return;
                            }
                        }
                    }
                }
                Err(e) => {
                    warn!("cluster read error: {}", e);
                    break;
                }
            }
        }
    }

    /// 将集群消息路由到本地服务
    fn dispatch_cluster_msg(registry: &Arc<Registry>, cm: ClusterMessage) {
        let msg_type = MessageType::from_u8(cm.msg_type);
        let msg = Message {
            source: cm.src_handle,
            destination: cm.dst_handle,
            session: cm.session,
            msg_type,
            data: cm.data.into(),
        };
        if let Err(e) = registry.send(msg) {
            warn!("cluster dispatch error: {}", e);
        }
    }

    /// 连接到对端节点，维护出站连接
    fn connect_to_peer(
        node: ClusterNode,
        node_senders: Arc<DashMap<u32, NodeSender>>,
    ) {
        tokio::spawn(async move {
            let (tx, mut rx) = mpsc::channel::<ClusterMessage>(1024);
            node_senders.insert(node.node_id, tx);

            loop {
                info!("cluster: connecting to node {} at {}", node.node_id, node.addr);
                match TcpStream::connect(&node.addr).await {
                    Ok(mut stream) => {
                        info!("cluster: connected to node {}", node.node_id);
                        loop {
                            match rx.recv().await {
                                Some(msg) => {
                                    match msg.encode() {
                                        Ok(bytes) => {
                                            if let Err(e) = stream.write_all(&bytes).await {
                                                warn!("cluster write error to node {}: {}", node.node_id, e);
                                                break;
                                            }
                                        }
                                        Err(e) => {
                                            warn!("cluster encode error: {}", e);
                                        }
                                    }
                                }
                                None => {
                                    debug!("cluster: sender channel closed for node {}", node.node_id);
                                    return;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        warn!("cluster: failed to connect to node {}: {}", node.node_id, e);
                    }
                }
                // 重连等待
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        });
    }
}

#[async_trait]
impl Service for ClusterService {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        let registry = ctx.registry().clone();
        let node_senders = Arc::clone(&self.node_senders);

        // 启动监听
        self.start_listener(Arc::clone(&registry), Arc::clone(&node_senders));

        // 连接到所有已知节点
        for peer in &self.config.peers {
            Self::connect_to_peer(peer.clone(), Arc::clone(&node_senders));
        }

        info!(
            "ClusterService initialized: node_id={} listen={}",
            self.config.node_id, self.config.listen_addr
        );
        Ok(())
    }

    async fn handle(&mut self, _ctx: &Context, msg: Message) -> CoreResult<()> {
        // ClusterService 本身不处理普通消息
        // 跨节点消息由 dispatch_cluster_msg 直接路由到目标服务
        debug!("ClusterService received unexpected message: {:?}", msg.msg_type);
        Ok(())
    }

    async fn shutdown(&mut self, _ctx: &Context) {
        info!("ClusterService shutting down");
        self.node_senders.clear();
    }
}
