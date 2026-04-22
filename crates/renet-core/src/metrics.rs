//! 节点可观测性指标收集
//!
//! [`NodeMetrics`] 是零分配的指标容器，通过 `Arc` 在 Registry / Scheduler / ClusterService
//! 之间共享。所有计数操作均为原子操作，启用检查在第一分支即返回，对热路径影响极小。
//!
//! # 启用控制
//!
//! - `NodeMetrics::enabled` 是运行时主开关，`false` 时所有 `record_*` 立即返回
//! - `ClusterService` 在每次心跳时从 Redis ctrl key 读取远端配置并同步本地开关
//!
//! # Redis 数据结构（写入方：renet-cluster MetricsReporter）
//!
//! ```text
//! {key}:metrics:{node_name}   Hash {
//!     "_node"          -> JSON { uptime_secs, services_count, enabled }
//!     "ServiceName"    -> JSON { handle, pending, capacity, processed, errors, status }
//!     "#3"             -> JSON { ... }   # 未命名服务以 #handle 作为 key
//! }
//!
//! {key}:ctrl:__global__       Hash { "metrics_enabled" -> "1"/"0" }
//! {key}:ctrl:{node_name}      Hash { "metrics_enabled" -> "1"/"0" }
//! ```

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::time::Instant;

use dashmap::DashMap;
use serde::Serialize;

use crate::ServiceHandle;

// ── 单服务计数器 ──────────────────────────────────────────────────────────────

/// 单个 actor 的运行时计数器（原子操作）
pub struct ServiceStats {
    pub processed: AtomicU64,
    pub errors: AtomicU64,
}

impl ServiceStats {
    pub(crate) fn new_arc() -> Arc<Self> {
        Arc::new(Self {
            processed: AtomicU64::new(0),
            errors: AtomicU64::new(0),
        })
    }
}

// ── 快照（只读，用于上报/展示） ───────────────────────────────────────────────

/// 单个 actor 的指标快照（按需读取，无锁）
#[derive(Debug, Clone, Serialize)]
pub struct ServiceSnapshot {
    /// 服务 handle（唯一 ID）
    pub handle: ServiceHandle,
    /// 注册名（`bind_name` 绑定的名字；未命名服务为 `None`）
    pub name: Option<String>,
    /// 消息队列当前积压数量
    pub queue_pending: usize,
    /// 消息队列最大容量
    pub queue_capacity: usize,
    /// 成功处理消息总数（自启动以来）
    pub processed: u64,
    /// 处理出错总数（自启动以来）
    pub errors: u64,
    /// 队列负载百分比（由字段派生，序列化时一并输出）
    pub load_pct: u8,
    /// 状态描述（由 load_pct 派生，序列化时一并输出）
    pub status: String,
}

impl ServiceSnapshot {
    /// 队列负载百分比 (0–100)
    pub fn queue_load_pct(&self) -> u8 {
        self.load_pct
    }

    /// 队列状态描述
    pub fn status_str(&self) -> &str {
        &self.status
    }
}

// ── NodeMetrics ───────────────────────────────────────────────────────────────

/// 节点级指标容器，由 Registry / Scheduler / ClusterService 共享。
///
/// 使用 `Arc<NodeMetrics>` 传递；调用方不需要锁。
pub struct NodeMetrics {
    /// 采集总开关（原子，可运行时切换）
    pub enabled: AtomicBool,
    /// 节点启动时间
    pub started_at: Instant,
    /// per-handle 计数器（handle 注册时插入，注销时移除）
    pub(crate) stats: DashMap<ServiceHandle, Arc<ServiceStats>>,
}

impl NodeMetrics {
    /// 创建新实例并包装在 `Arc` 中。
    ///
    /// `enabled` 为初始采集开关状态；可在运行时通过 [`Self::set_enabled`] 修改。
    pub fn new(enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            enabled: AtomicBool::new(enabled),
            started_at: Instant::now(),
            stats: DashMap::new(),
        })
    }

    // ── 开关控制 ──────────────────────────────────────────────────────────────

    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// 运行时切换采集开关（线程安全）
    pub fn set_enabled(&self, v: bool) {
        self.enabled.store(v, Ordering::Relaxed);
    }

    // ── Registry 钩子 ─────────────────────────────────────────────────────────

    /// 服务注册时调用（由 `Registry::register_async` 触发）
    pub fn on_register(&self, handle: ServiceHandle) {
        self.stats.insert(handle, ServiceStats::new_arc());
    }

    /// 服务注销时调用（由 `Registry::unregister` 触发）
    pub fn on_unregister(&self, handle: ServiceHandle) {
        self.stats.remove(&handle);
    }

    // ── Scheduler 热路径 ──────────────────────────────────────────────────────

    /// 消息成功处理后调用（由 `Scheduler::service_loop` 调用）
    ///
    /// 当 `enabled = false` 时，第一个分支立即返回，无 cache miss。
    #[inline]
    pub fn record_processed(&self, handle: ServiceHandle) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        if let Some(s) = self.stats.get(&handle) {
            s.processed.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// 消息处理出错后调用（由 `Scheduler::service_loop` 调用）
    #[inline]
    pub fn record_error(&self, handle: ServiceHandle) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        if let Some(s) = self.stats.get(&handle) {
            s.errors.fetch_add(1, Ordering::Relaxed);
        }
    }

    // ── 读取 ──────────────────────────────────────────────────────────────────

    /// 节点运行时长（秒）
    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    /// 当前已注册服务数量
    pub fn services_count(&self) -> usize {
        self.stats.len()
    }

    /// 读取单个 handle 的 (processed, errors)；handle 不存在返回 `None`
    pub fn read_stats(&self, handle: ServiceHandle) -> Option<(u64, u64)> {
        self.stats.get(&handle).map(|s| {
            (
                s.processed.load(Ordering::Relaxed),
                s.errors.load(Ordering::Relaxed),
            )
        })
    }

    /// 重置所有计数器归零（关闭指标时调用，清除历史数据）
    pub fn reset_stats(&self) {
        for entry in self.stats.iter() {
            entry.value().processed.store(0, Ordering::Relaxed);
            entry.value().errors.store(0, Ordering::Relaxed);
        }
    }
}
