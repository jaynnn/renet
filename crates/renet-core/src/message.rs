use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::ServiceHandle;

/// 消息类型，对应 skynet 的 ptype
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MessageType {
    /// 普通文本/二进制消息
    Text = 0,
    /// RPC 响应
    Response = 1,
    /// 错误响应
    Error = 2,
    /// 系统消息（启动、停止等）
    System = 3,
    /// 网络事件（来自 socket 层）
    Socket = 4,
    /// 定时器触发
    Timer = 5,
    /// 集群消息
    Cluster = 6,
    /// 用户自定义（7-255）
    Custom(u8),
}

impl MessageType {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Text,
            1 => Self::Response,
            2 => Self::Error,
            3 => Self::System,
            4 => Self::Socket,
            5 => Self::Timer,
            6 => Self::Cluster,
            n => Self::Custom(n),
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Text => 0,
            Self::Response => 1,
            Self::Error => 2,
            Self::System => 3,
            Self::Socket => 4,
            Self::Timer => 5,
            Self::Cluster => 6,
            Self::Custom(n) => n,
        }
    }
}

/// 系统消息载荷
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SystemPayload {
    /// 服务启动完成
    Started,
    /// 请求服务停止
    Stop,
    /// 服务已停止
    Stopped,
}

/// 核心消息结构，对应 skynet_message
#[derive(Debug, Clone)]
pub struct Message {
    /// 发送方 handle（0 表示系统/匿名）
    pub source: ServiceHandle,
    /// 目标 handle
    pub destination: ServiceHandle,
    /// 会话 ID，用于 RPC call/response 配对（0 表示无会话）
    pub session: u32,
    /// 消息类型
    pub msg_type: MessageType,
    /// 消息数据
    pub data: Bytes,
}

impl Message {
    /// 创建一条普通消息
    pub fn new(
        source: ServiceHandle,
        destination: ServiceHandle,
        msg_type: MessageType,
        data: impl Into<Bytes>,
    ) -> Self {
        Self {
            source,
            destination,
            session: 0,
            msg_type,
            data: data.into(),
        }
    }

    /// 创建一条带 session 的 RPC 请求消息
    pub fn request(
        source: ServiceHandle,
        destination: ServiceHandle,
        session: u32,
        data: impl Into<Bytes>,
    ) -> Self {
        Self {
            source,
            destination,
            session,
            msg_type: MessageType::Text,
            data: data.into(),
        }
    }

    /// 创建 RPC 响应消息
    pub fn response(
        source: ServiceHandle,
        destination: ServiceHandle,
        session: u32,
        data: impl Into<Bytes>,
    ) -> Self {
        Self {
            source,
            destination,
            session,
            msg_type: MessageType::Response,
            data: data.into(),
        }
    }

    /// 创建错误响应消息
    pub fn error(
        source: ServiceHandle,
        destination: ServiceHandle,
        session: u32,
        msg: impl Into<Bytes>,
    ) -> Self {
        Self {
            source,
            destination,
            session,
            msg_type: MessageType::Error,
            data: msg.into(),
        }
    }

    /// 创建系统消息
    pub fn system(destination: ServiceHandle, payload: SystemPayload) -> Self {
        let data = serde_json::to_vec(&payload)
            .unwrap_or_default()
            .into();
        Self {
            source: 0,
            destination,
            session: 0,
            msg_type: MessageType::System,
            data,
        }
    }
}
