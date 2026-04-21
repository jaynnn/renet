//! 集群通信协议
//!
//! 节点间消息格式：4 字节长度头（大端）+ bincode 序列化的 ClusterMessage

use bytes::{Buf, BufMut, Bytes, BytesMut};
use serde::{Deserialize, Serialize};

use renet_core::ServiceHandle;

/// 集群消息（节点间传输的数据包）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterMessage {
    /// 源节点 ID
    pub src_node: u32,
    /// 目标节点 ID
    pub dst_node: u32,
    /// 目标服务 handle（在目标节点上）
    pub dst_handle: ServiceHandle,
    /// 源服务 handle（在源节点上，用于回复）
    pub src_handle: ServiceHandle,
    /// 会话 ID（RPC 配对）
    pub session: u32,
    /// 消息类型（对应 renet_core::MessageType 的 u8 值）
    pub msg_type: u8,
    /// 消息数据
    pub data: Vec<u8>,
}

impl ClusterMessage {
    /// 编码为带长度头的字节流
    pub fn encode(&self) -> anyhow::Result<Bytes> {
        let payload = bincode::serde::encode_to_vec(self, bincode::config::standard())?;
        let mut buf = BytesMut::with_capacity(4 + payload.len());
        buf.put_u32(payload.len() as u32);
        buf.put_slice(&payload);
        Ok(buf.freeze())
    }

    /// 从字节流解码（消耗 4 字节长度头 + payload）
    /// 返回 None 表示数据不足
    pub fn decode(buf: &mut BytesMut) -> anyhow::Result<Option<Self>> {
        if buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        if buf.len() < 4 + len {
            return Ok(None);
        }
        buf.advance(4);
        let payload = buf.split_to(len);
        let (msg, _) = bincode::serde::decode_from_slice(&payload, bincode::config::standard())?;
        Ok(Some(msg))
    }
}
