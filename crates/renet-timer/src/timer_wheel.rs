//! 时间轮定时器实现
//!
//! 对应 skynet 的 `skynet_timer`，采用经典的分层时间轮（Hierarchical Timing Wheel）：
//! - 第 1 层：256 个槽，精度 10ms，覆盖 2.56s
//! - 第 2-5 层：64 个槽，精度逐层 ×64，覆盖更长时间
//!
//! 定时器触发时向目标服务发送 `MessageType::Timer` 消息。

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use parking_lot::Mutex;
use renet_core::{Message, MessageType, Registry, ServiceHandle};
use tokio::task::JoinHandle;
use tracing::{debug, trace};

/// 定时器 handle（唯一 ID）
pub type TimerHandle = u64;

/// 单个定时器条目
struct TimerEntry {
    /// 触发时的 tick 数
    expire: u64,
    /// 目标服务 handle
    target: ServiceHandle,
    /// 用户自定义 session（回调时原样返回）
    session: u32,
    /// 是否重复
    repeat: bool,
    /// 重复间隔（tick 数）
    interval_ticks: u64,
}

/// 时间轮槽（每个槽存放到期的定时器 handle 列表）
type Slot = Vec<TimerHandle>;

const NEAR_BITS: usize = 8;
const LEVEL_BITS: usize = 6;
const NEAR_SIZE: usize = 1 << NEAR_BITS; // 256
const LEVEL_SIZE: usize = 1 << LEVEL_BITS; // 64
const NEAR_MASK: u64 = (NEAR_SIZE - 1) as u64;
const LEVEL_MASK: u64 = (LEVEL_SIZE - 1) as u64;
const LEVELS: usize = 4;

struct WheelInner {
    /// 第 1 层（near wheel）：256 槽
    near: Vec<Slot>,
    /// 第 2-5 层（level wheels）：各 64 槽
    levels: Vec<Vec<Slot>>,
    /// 所有定时器条目
    entries: HashMap<TimerHandle, TimerEntry>,
    /// 当前 tick
    current_tick: u64,
}

impl WheelInner {
    fn new() -> Self {
        Self {
            near: (0..NEAR_SIZE).map(|_| Vec::new()).collect(),
            levels: (0..LEVELS)
                .map(|_| (0..LEVEL_SIZE).map(|_| Vec::new()).collect())
                .collect(),
            entries: HashMap::new(),
            current_tick: 0,
        }
    }

    /// 将定时器插入对应的槽
    fn add_timer(&mut self, handle: TimerHandle, expire: u64) {
        let current = self.current_tick;
        let diff = expire.saturating_sub(current);

        if diff < NEAR_SIZE as u64 {
            // 落在第 1 层
            let idx = (expire & NEAR_MASK) as usize;
            self.near[idx].push(handle);
        } else {
            // 落在第 2-5 层
            let mut level_diff = diff >> NEAR_BITS;
            for level in 0..LEVELS {
                if level_diff < LEVEL_SIZE as u64 {
                    let idx = ((expire >> (NEAR_BITS + level * LEVEL_BITS)) & LEVEL_MASK) as usize;
                    self.levels[level][idx].push(handle);
                    return;
                }
                level_diff >>= LEVEL_BITS;
            }
            // 超出最大范围，放入最后一层的最后一个槽
            let idx = ((expire >> (NEAR_BITS + (LEVELS - 1) * LEVEL_BITS)) & LEVEL_MASK) as usize;
            self.levels[LEVELS - 1][idx].push(handle);
        }
    }

    /// 将高层槽中到期的定时器重新分配到低层
    fn cascade(&mut self, level: usize) {
        let idx = ((self.current_tick >> (NEAR_BITS + level * LEVEL_BITS)) & LEVEL_MASK) as usize;
        let handles: Vec<TimerHandle> = std::mem::take(&mut self.levels[level][idx]);
        for h in handles {
            if let Some(entry) = self.entries.get(&h) {
                let expire = entry.expire;
                self.add_timer(h, expire);
            }
        }
    }

    /// 推进一个 tick，返回本 tick 到期的定时器 handle 列表
    fn tick(&mut self) -> Vec<TimerHandle> {
        self.current_tick += 1;
        let tick = self.current_tick;

        // 当 near wheel 转完一圈时，级联高层
        if tick & NEAR_MASK == 0 {
            let level_tick = tick >> NEAR_BITS;
            for level in 0..LEVELS {
                if level_tick & LEVEL_MASK == 0 {
                    self.cascade(level);
                } else {
                    self.cascade(level);
                    break;
                }
            }
        }

        let idx = (tick & NEAR_MASK) as usize;
        std::mem::take(&mut self.near[idx])
    }
}

/// 时间轮定时器
///
/// # 使用示例
/// ```rust,no_run
/// use renet_timer::TimerWheel;
/// use renet_core::Registry;
/// use std::sync::Arc;
///
/// let registry = Registry::new();
/// let wheel = TimerWheel::new(Arc::clone(&registry));
/// wheel.start(); // 启动后台 tick 任务
///
/// // 1 秒后向 handle=1 的服务发送 Timer 消息，session=42
/// wheel.timeout(1, std::time::Duration::from_secs(1), 42);
/// ```
pub struct TimerWheel {
    inner: Arc<Mutex<WheelInner>>,
    registry: Arc<Registry>,
    next_id: Arc<AtomicU64>,
    /// tick 间隔（默认 10ms）
    tick_interval: Duration,
}

impl TimerWheel {
    /// 创建时间轮，tick 精度 10ms
    pub fn new(registry: Arc<Registry>) -> Self {
        Self::with_interval(registry, Duration::from_millis(10))
    }

    /// 创建时间轮，自定义 tick 间隔
    pub fn with_interval(registry: Arc<Registry>, tick_interval: Duration) -> Self {
        Self {
            inner: Arc::new(Mutex::new(WheelInner::new())),
            registry,
            next_id: Arc::new(AtomicU64::new(1)),
            tick_interval,
        }
    }

    /// 启动后台 tick 任务，返回 JoinHandle（可用于取消）
    pub fn start(&self) -> JoinHandle<()> {
        let inner = Arc::clone(&self.inner);
        let registry = Arc::clone(&self.registry);
        let interval = self.tick_interval;

        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                let expired = {
                    let mut w = inner.lock();
                    w.tick()
                };

                for handle in expired {
                    let entry = {
                        let mut w = inner.lock();
                        if let Some(e) = w.entries.get(&handle) {
                            let repeat = e.repeat;
                            let interval_ticks = e.interval_ticks;
                            let target = e.target;
                            let session = e.session;
                            let expire = e.expire;
                            if repeat {
                                let new_expire = expire + interval_ticks;
                                w.entries.get_mut(&handle).unwrap().expire = new_expire;
                                w.add_timer(handle, new_expire);
                            } else {
                                w.entries.remove(&handle);
                            }
                            Some((target, session))
                        } else {
                            None
                        }
                    };

                    if let Some((target, session)) = entry {
                        let msg = Message {
                            source: 0,
                            destination: target,
                            session,
                            msg_type: MessageType::Timer,
                            data: bytes::Bytes::new(),
                        };
                        if let Err(e) = registry.send(msg) {
                            trace!("timer send error: {}", e);
                        }
                    }
                }
            }
        })
    }

    /// 注册一次性定时器
    ///
    /// - `target`：目标服务 handle
    /// - `delay`：延迟时间
    /// - `session`：回调时携带的 session ID
    pub fn timeout(&self, target: ServiceHandle, delay: Duration, session: u32) -> TimerHandle {
        let ticks = self.duration_to_ticks(delay).max(1);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut w = self.inner.lock();
        let expire = w.current_tick + ticks;
        w.entries.insert(
            id,
            TimerEntry {
                expire,
                target,
                session,
                repeat: false,
                interval_ticks: 0,
            },
        );
        w.add_timer(id, expire);
        debug!("timer {} registered: target={} delay={:?}", id, target, delay);
        id
    }

    /// 注册重复定时器
    ///
    /// - `target`：目标服务 handle
    /// - `interval`：触发间隔
    /// - `session`：回调时携带的 session ID
    pub fn interval(&self, target: ServiceHandle, interval: Duration, session: u32) -> TimerHandle {
        let ticks = self.duration_to_ticks(interval).max(1);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut w = self.inner.lock();
        let expire = w.current_tick + ticks;
        w.entries.insert(
            id,
            TimerEntry {
                expire,
                target,
                session,
                repeat: true,
                interval_ticks: ticks,
            },
        );
        w.add_timer(id, expire);
        debug!("interval timer {} registered: target={} interval={:?}", id, target, interval);
        id
    }

    /// 取消定时器
    pub fn cancel(&self, handle: TimerHandle) {
        let mut w = self.inner.lock();
        w.entries.remove(&handle);
        debug!("timer {} cancelled", handle);
    }

    /// 将 Duration 转换为 tick 数
    fn duration_to_ticks(&self, d: Duration) -> u64 {
        let interval_ms = self.tick_interval.as_millis() as u64;
        let d_ms = d.as_millis() as u64;
        (d_ms + interval_ms - 1) / interval_ms
    }
}
