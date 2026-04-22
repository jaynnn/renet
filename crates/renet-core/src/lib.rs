/// 服务 Handle 类型（对应 skynet 的 uint32_t handle）
/// 0 保留为"无效/系统"
pub type ServiceHandle = u32;

pub mod context;
pub mod error;
pub mod message;
pub mod metrics;
pub mod registry;
pub mod scheduler;
pub mod service;

// 便捷 re-export
pub use context::Context;
pub use error::{CoreError, CoreResult};
pub use message::{Message, MessageType, SystemPayload};
pub use metrics::{NodeMetrics, ServiceSnapshot};
pub use registry::Registry;
pub use scheduler::Scheduler;
pub use service::Service;
