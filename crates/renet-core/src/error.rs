use thiserror::Error;

use crate::ServiceHandle;

/// renet-core 统一错误类型
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("service not found: handle={0}")]
    ServiceNotFound(ServiceHandle),

    #[error("service name not found: name={0}")]
    NameNotFound(String),

    #[error("service already exists: name={0}")]
    NameAlreadyExists(String),

    #[error("send message failed: target={0}")]
    SendFailed(ServiceHandle),

    #[error("channel closed")]
    ChannelClosed,

    #[error("scheduler already stopped")]
    SchedulerStopped,

    #[error("rpc timeout: session={0}")]
    RpcTimeout(u32),

    #[error("rpc cancelled: session={0}")]
    RpcCancelled(u32),

    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub type CoreResult<T> = Result<T, CoreError>;
