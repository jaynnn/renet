//! 集群节点管理
//!
//! 对应 skynet 的 cluster 模块：
//! - 每个节点有唯一 node_id
//! - 节点间通过 TCP 长连接通信
//! - ClusterService 作为一个 Service 运行，负责路由跨节点消息

use std::sync::Arc;
use std::time::Duration;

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

use crate::discovery::{NodeDiscovery, StaticDiscovery};
use crate::proto::ClusterMessage;

/// 集群节点信息
#[derive(Debug, Clone)]
pub struct ClusterNode {
    /// 内部路由 ID（u32），由 `name` 通过 FNV-1a 哈希派生，或显式指定
    pub node_id: u32,
    /// 节点地址（host:port）
    pub addr: String,
    /// 人类可读的节点名称（用于 Redis 发现时作为 Hash field key）
    pub name: String,
}

impl ClusterNode {
    /// 从节点名派生确定性 `node_id`（FNV-1a 32-bit）。
    ///
    /// 相同的名字在所有机器上始终产生相同的 ID，无需持久化。
    pub fn id_from_name(name: &str) -> u32 {
        fnv1a_32(name.as_bytes())
    }

    /// 用名字和地址创建节点，node_id 自动从名字派生。
    pub fn named(name: impl Into<String>, addr: impl Into<String>) -> Self {
        let name = name.into();
        let node_id = Self::id_from_name(&name);
        Self { node_id, addr: addr.into(), name }
    }
}

/// FNV-1a 32-bit 哈希（无外部依赖）
pub fn fnv1a_32(data: &[u8]) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    for &byte in data {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(16_777_619);
    }
    // 避免 0（保留值）
    if hash == 0 { 1 } else { hash }
}

/// 集群配置
pub struct ClusterConfig {
    /// 本节点 ID（由 node_name 派生或显式指定）
    pub node_id: u32,
    /// 本节点名称（人类可读，作为 Redis Hash field key）
    pub node_name: String,
    /// 本节点监听地址
    pub listen_addr: String,
    /// 节点发现策略（默认使用 [`StaticDiscovery`]）
    pub discovery: Arc<dyn NodeDiscovery>,
    /// 节点发现刷新间隔；动态数据源（如 Redis）建议设为 10–30s
    pub discovery_interval: Duration,
    /// 连接失败时的最大重连等待时间（指数退避上限）
    pub max_reconnect_interval: Duration,
}

impl ClusterConfig {
    /// 使用固定节点列表构建配置（向后兼容）
    pub fn with_static_peers(
        node_id: u32,
        listen_addr: impl Into<String>,
        peers: Vec<ClusterNode>,
    ) -> Self {
        Self {
            node_id,
            node_name: node_id.to_string(),
            listen_addr: listen_addr.into(),
            discovery: Arc::new(StaticDiscovery::new(peers)),
            discovery_interval: Duration::from_secs(60),
            max_reconnect_interval: Duration::from_secs(30),
        }
    }

    /// 使用自定义节点发现策略构建配置
    pub fn with_discovery(
        node_id: u32,
        listen_addr: impl Into<String>,
        discovery: impl NodeDiscovery,
        discovery_interval: Duration,
    ) -> Self {
        Self {
            node_id,
            node_name: node_id.to_string(),
            listen_addr: listen_addr.into(),
            discovery: Arc::new(discovery),
            discovery_interval,
            max_reconnect_interval: Duration::from_secs(30),

        }
    }

    /// 使用节点名称构建配置，`node_id` 自动从名称派生（推荐 Redis 场景）。
    ///
    /// 相同的名字在所有机器上始终产生相同的内部 ID。
    pub fn with_name(
        node_name: impl Into<String>,
        listen_addr: impl Into<String>,
        discovery: impl NodeDiscovery,
        discovery_interval: Duration,
    ) -> Self {
        let node_name = node_name.into();
        let node_id = ClusterNode::id_from_name(&node_name);
        Self {
            node_id,
            node_name,
            listen_addr: listen_addr.into(),
            discovery: Arc::new(discovery),
            discovery_interval,
            max_reconnect_interval: Duration::from_secs(30),
        }
    }

    /// 设置最大重连间隔（构建者模式）
    pub fn with_max_reconnect(mut self, max_reconnect_interval: Duration) -> Self {
        self.max_reconnect_interval = max_reconnect_interval;
        self
    }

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

    /// 连接到对端节点，维护出站连接（带指数退避重试）
    ///
    /// 重试策略：500ms → 1s → 2s → 4s → 8s → 16s → 32s（上限 `max_reconnect_interval`）。
    /// 连接成功后若断开，重试计数重置，以 500ms 开始新一轮退避。
    fn connect_to_peer(
        node: ClusterNode,
        node_senders: Arc<DashMap<u32, NodeSender>>,
        max_reconnect_interval: Duration,
    ) {
        tokio::spawn(async move {
            let (tx, mut rx) = mpsc::channel::<ClusterMessage>(1024);
            node_senders.insert(node.node_id, tx);

            // attempt: 本轮连接失败次数；成功后重置为 0
            let mut attempt: u32 = 0;

            'outer: loop {
                attempt += 1;
                info!(
                    "cluster: connecting to node {} at {} (attempt {})",
                    node.node_id, node.addr, attempt
                );

                match TcpStream::connect(&node.addr).await {
                    Ok(mut stream) => {
                        info!(
                            "cluster: connected to node {} after {} attempt(s)",
                            node.node_id, attempt
                        );
                        attempt = 0; // 连接成功，重置计数

                        loop {
                            match rx.recv().await {
                                Some(msg) => match msg.encode() {
                                    Ok(bytes) => {
                                        if let Err(e) = stream.write_all(&bytes).await {
                                            warn!(
                                                "cluster: write error to node {}: {}, will reconnect",
                                                node.node_id, e
                                            );
                                            break;
                                        }
                                    }
                                    Err(e) => {
                                        warn!("cluster: encode error for node {}: {}", node.node_id, e);
                                    }
                                },
                                None => {
                                    // Sender 已从 node_senders 中移除，任务退出
                                    info!(
                                        "cluster: peer {} channel closed, stopping connect task",
                                        node.node_id
                                    );
                                    node_senders.remove(&node.node_id);
                                    break 'outer;
                                }
                            }
                        }
                        // 连接断开后重新计入失败轮次
                        warn!(
                            "cluster: connection to node {} lost, scheduling reconnect",
                            node.node_id
                        );
                    }
                    Err(e) => {
                        warn!(
                            "cluster: failed to connect to node {} at {} (attempt {}): {}",
                            node.node_id, node.addr, attempt, e
                        );
                    }
                }

                // 指数退避：500ms * 2^attempt，上限 max_reconnect_interval
                let delay = Duration::from_millis(500)
                    .saturating_mul(2u32.pow(attempt.min(6)))
                    .min(max_reconnect_interval);
                info!(
                    "cluster: will retry node {} in {:?} (next attempt: {})",
                    node.node_id,
                    delay,
                    attempt + 1
                );
                tokio::time::sleep(delay).await;
            }
        });
    }

    /// 后台节点发现刷新任务
    ///
    /// 每隔 `interval`：
    /// 1. 重新注册自身（心跳续租）
    /// 2. 若配置了 `report_fn`，上报节点指标到 Redis
    /// 3. 调用 `discovery.resolve()`，对新出现节点发起连接
    /// 失败时按指数退避重试最多 3 次
    fn start_discovery_task(
        self_node_id: u32,
        self_node: ClusterNode,
        discovery: Arc<dyn NodeDiscovery>,
        interval: Duration,
        node_senders: Arc<DashMap<u32, NodeSender>>,
        max_reconnect_interval: Duration,
        registry: Arc<Registry>,
    ) {
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;

                debug!("cluster: running periodic node discovery refresh");

                // 心跳：重新注册自身
                if let Err(e) = discovery.register(&self_node).await {
                    warn!("cluster: heartbeat re-registration failed: {}", e);
                }

                // 刷新节点列表，失败时指数退避重试，最多 3 次
                let mut disc_attempt = 0u32;
                let nodes = loop {
                    disc_attempt += 1;
                    match discovery.resolve().await {
                        Ok(nodes) => {
                            debug!(
                                "cluster: discovery refresh returned {} peer(s)",
                                nodes.len()
                            );
                            break nodes;
                        }
                        Err(e) => {
                            warn!(
                                "cluster: node discovery failed (attempt {}/3): {}",
                                disc_attempt, e
                            );
                            if disc_attempt >= 3 {
                                error!(
                                    "cluster: giving up discovery refresh after {} attempts, \
                                     will retry in {:?}",
                                    disc_attempt, interval
                                );
                                break vec![];
                            }
                            let retry_delay =
                                Duration::from_secs(2u64.pow(disc_attempt));
                            warn!(
                                "cluster: retrying discovery in {:?}",
                                retry_delay
                            );
                            tokio::time::sleep(retry_delay).await;
                        }
                    }
                };

                // 对发现的新节点发起连接
                for peer in nodes {
                    if peer.node_id == self_node_id {
                        continue;
                    }
                    if !node_senders.contains_key(&peer.node_id) {
                        info!(
                            "cluster: discovery found new node {} at {}, connecting",
                            peer.node_id, peer.addr
                        );
                        Self::connect_to_peer(
                            peer,
                            Arc::clone(&node_senders),
                            max_reconnect_interval,
                        );
                    }
                }
            }
        });
    }
} // impl ClusterService

#[async_trait]
impl Service for ClusterService {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        let registry = ctx.registry().clone();
        let node_senders = Arc::clone(&self.node_senders);
        let node_id = self.config.node_id;
        let self_node = ClusterNode {
            node_id,
            addr: self.config.listen_addr.clone(),
            name: self.config.node_name.clone(),
        };

        // 启动监听
        self.start_listener(Arc::clone(&registry), Arc::clone(&node_senders));

        // 自注册（带重试）
        info!("cluster: registering self node {} to discovery backend", node_id);
        let mut reg_ok = false;
        for attempt in 1u32..=3 {
            match self.config.discovery.register(&self_node).await {
                Ok(()) => {
                    info!("cluster: self-registration succeeded (attempt {})", attempt);
                    reg_ok = true;
                    break;
                }
                Err(e) => {
                    warn!(
                        "cluster: self-registration failed (attempt {}/3): {}",
                        attempt, e
                    );
                    if attempt < 3 {
                        let delay = Duration::from_secs(2u64.pow(attempt));
                        warn!("cluster: retrying registration in {:?}", delay);
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }
        if !reg_ok {
            error!(
                "cluster: self-registration permanently failed; \
                 node will not appear in discovery until next refresh cycle"
            );
        }

        // 初次节点发现
        info!("cluster: running initial node discovery");
        let initial_peers = match self.config.discovery.resolve().await {
            Ok(peers) => {
                info!("cluster: initial discovery found {} peer(s)", peers.len());
                peers
            }
            Err(e) => {
                warn!(
                    "cluster: initial node discovery failed, starting with empty peer list: {}",
                    e
                );
                vec![]
            }
        };

        for peer in initial_peers {
            if peer.node_id == node_id {
                continue; // 跳过本节点
            }
            Self::connect_to_peer(
                peer,
                Arc::clone(&node_senders),
                self.config.max_reconnect_interval,
            );
        }

        // 启动后台节点发现刷新任务
        Self::start_discovery_task(
            node_id,
            self_node,
            Arc::clone(&self.config.discovery),
            self.config.discovery_interval,
            Arc::clone(&node_senders),
            self.config.max_reconnect_interval,
            Arc::clone(&registry),
        );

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
