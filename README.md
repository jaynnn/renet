# renet

> 一个仿照 [skynet](https://github.com/cloudwu/skynet) 设计的纯 Rust 轻量级游戏服务器框架

[![Rust](https://img.shields.io/badge/rust-1.75%2B-orange)](https://www.rust-lang.org)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

---

## 目录

- [设计理念](#设计理念)
- [架构概览](#架构概览)
- [快速开始](#快速开始)
- [核心概念](#核心概念)
  - [Service（服务）](#service服务)
  - [ServiceHandle](#servicehandle)
  - [Message（消息）](#message消息)
  - [Context（上下文）](#context上下文)
  - [Engine（引擎）](#engine引擎)
- [消息传递](#消息传递)
  - [fire-and-forget（单向发送）](#fire-and-forget单向发送)
  - [RPC call/response](#rpc-callresponse)
- [定时器](#定时器)
- [网络层（GateService）](#网络层gateservice)
- [集群（ClusterService）](#集群clusterservice)
- [完整示例](#完整示例)
- [性能测试](#性能测试)
- [依赖库](#依赖库)

---

## 设计理念

renet 的核心思想来自 skynet：

| skynet 概念 | renet 对应实现 |
|------------|--------------|
| `skynet_context` | `Context` |
| `skynet_module` | `Service` trait |
| `handle` | `ServiceHandle` (u32) |
| `skynet_globalmq` | tokio mpsc 双通道调度 |
| `skynet_timer` | 分层时间轮 `TimerWheel` |
| socket 线程 | `SocketManager` + `GateService` |
| cluster 模块 | `ClusterService` |

**核心原则：**
- 服务之间**只通过消息通信**，不共享内存
- 每个服务有独立的消息队列，同一时刻只有一个 task 处理该服务的消息
- 支持在 `handle()` 内部发起 RPC `call()` 并 `await`，不会死锁

---

## 架构概览

```
┌─────────────────────────────────────────────────────────┐
│                        renet Engine                     │
│                                                         │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐             │
│  │Service A │  │Service B │  │Service C │  ...         │
│  │(Actor)   │  │(Actor)   │  │(Actor)   │             │
│  └────┬─────┘  └────┬─────┘  └────┬─────┘             │
│       │  msg_rx      │  msg_rx      │  msg_rx           │
│       │  resp_rx     │  resp_rx     │  resp_rx          │
│  ┌────▼──────────────▼──────────────▼────────────────┐ │
│  │              Registry（服务注册表）                 │ │
│  │   handle -> (msg_tx, resp_tx)                      │ │
│  │   name   -> handle                                 │ │
│  └────────────────────────────────────────────────────┘ │
│                                                         │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  │
│  │  TimerWheel  │  │SocketManager │  │ClusterService│  │
│  │  (时间轮)    │  │  (TCP网络)   │  │  (集群通信)  │  │
│  └──────────────┘  └──────────────┘  └──────────────┘  │
└─────────────────────────────────────────────────────────┘
```

**双通道设计（解决 RPC 死锁）：**
```
普通消息 (Text/Socket/Timer/System)  →  msg_tx  →  msg_rx  →  消息循环
Response/Error 消息                  →  resp_tx →  resp_rx →  call() 直接读取
```

---

## 快速开始

在 `Cargo.toml` 中添加依赖：

```toml
[dependencies]
renet = { path = "crates/renet" }
tokio = { version = "1", features = ["full"] }
async-trait = "0.1"
```

最简单的服务：

```rust
use async_trait::async_trait;
use renet::prelude::*;

struct HelloService;

#[async_trait]
impl Service for HelloService {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        println!("HelloService started, handle={}", ctx.handle());
        Ok(())
    }

    async fn handle(&mut self, _ctx: &Context, msg: Message) -> CoreResult<()> {
        println!("received: {}", String::from_utf8_lossy(&msg.data));
        Ok(())
    }
}

#[tokio::main]
async fn main() {
    let engine = Engine::new();
    let handle = engine.spawn(HelloService).unwrap();
    engine.send_text(handle, "hello world").unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
}
```

---

## 核心概念

### Service（服务）

服务是 renet 的最小执行单元，对应 skynet 的 `skynet_module`。

实现 `Service` trait：

```rust
use async_trait::async_trait;
use renet::prelude::*;

struct MyService {
    count: u32,
}

#[async_trait]
impl Service for MyService {
    /// 服务启动时调用一次（可选）
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        println!("MyService started, handle={}", ctx.handle());
        // 可以在这里注册名字、启动定时器、建立连接等
        ctx.register_name("my_service")?;
        Ok(())
    }

    /// 每收到一条消息调用一次（必须实现）
    async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
        self.count += 1;
        match msg.msg_type {
            MessageType::Text => {
                let text = String::from_utf8_lossy(&msg.data);
                println!("[{}] received: {}", self.count, text);
            }
            MessageType::Timer => {
                println!("timer fired! session={}", msg.session);
            }
            _ => {}
        }
        Ok(())
    }

    /// 服务停止时调用（可选）
    async fn shutdown(&mut self, _ctx: &Context) {
        println!("MyService shutting down");
    }
}
```

### ServiceHandle

`ServiceHandle` 是 `u32` 类型，是服务的唯一标识符（类似 skynet 的 handle）。

```rust
let engine = Engine::new();

// 注册服务，获取 handle
let handle = engine.spawn(MyService { count: 0 })?;

// 注册服务并绑定名字
let handle = engine.spawn_named("my_service", MyService { count: 0 })?;

// 通过名字查找 handle（在服务内部）
let target = ctx.lookup("my_service")?;
```

### Message（消息）

```rust
pub struct Message {
    pub source: ServiceHandle,      // 发送方（0 = 系统）
    pub destination: ServiceHandle, // 目标服务
    pub session: u32,               // RPC 会话 ID（0 = 无会话）
    pub msg_type: MessageType,      // 消息类型
    pub data: Bytes,                // 消息数据
}

pub enum MessageType {
    Text,       // 普通文本/二进制消息
    Response,   // RPC 响应
    Error,      // 错误响应
    System,     // 系统消息（停止等）
    Socket,     // 网络事件
    Timer,      // 定时器触发
    Cluster,    // 集群消息
    Custom(u8), // 用户自定义（7-255）
}
```

### Context（上下文）

每个服务在 `init()` 和 `handle()` 中都会收到 `&Context`，通过它与外界交互：

```rust
// 获取自身 handle
let my_handle = ctx.handle();

// 发送消息（fire-and-forget）
ctx.send_text(target_handle, "hello")?;
ctx.send(target_handle, MessageType::Custom(10), data)?;

// 通过名字发送
ctx.send_to("other_service", MessageType::Text, "hello")?;

// RPC 调用（等待响应，带超时）
let reply = ctx.call(target_handle, "request data", Duration::from_secs(5)).await?;

// 回复 RPC 请求
ctx.ret(&msg, "response data")?;
ctx.ret_error(&msg, "error message")?;

// 注册/查找名字
ctx.register_name("my_service")?;
let handle = ctx.lookup("other_service")?;

// 获取注册表（高级用法）
let registry = ctx.registry();
```

### Engine（引擎）

`Engine` 是框架的入口，封装了 `Registry` 和 `Scheduler`：

```rust
let engine = Engine::new();

// 注册服务
let handle = engine.spawn(MyService::new())?;
let handle = engine.spawn_named("gate", GateService::new(config))?;

// 从外部发送消息
engine.send_text(handle, "hello")?;
engine.send_to("my_service", "hello")?;

// 停止服务
engine.stop(handle)?;

// 创建定时器
let timer = engine.timer();
timer.start();
```

---

## 消息传递

### fire-and-forget（单向发送）

```rust
// 在服务内部
async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
    // 发送给指定 handle
    ctx.send_text(other_handle, "ping")?;

    // 发送给命名服务
    ctx.send_to("logger", MessageType::Text, "log message")?;

    // 发送自定义类型消息
    ctx.send(other_handle, MessageType::Custom(42), my_data)?;
    Ok(())
}
```

### RPC call/response

**调用方：**

```rust
async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
    // 发起 RPC，等待最多 5 秒
    match ctx.call(db_handle, "GET user:123", Duration::from_secs(5)).await {
        Ok(data) => {
            println!("got: {}", String::from_utf8_lossy(&data));
        }
        Err(CoreError::RpcTimeout(_)) => {
            println!("timeout!");
        }
        Err(e) => return Err(e),
    }
    Ok(())
}
```

**响应方：**

```rust
async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
    if msg.session != 0 {
        // 这是一个 RPC 请求，需要回复
        let result = process(&msg.data);
        ctx.ret(&msg, result)?;
        // 或者回复错误
        // ctx.ret_error(&msg, "not found")?;
    }
    Ok(())
}
```

---

## 定时器

```rust
use renet::TimerWheel;
use std::time::Duration;

// 在 init() 中创建定时器
async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
    let wheel = TimerWheel::new(ctx.registry().clone());
    wheel.start(); // 启动后台 tick 任务

    let handle = ctx.handle();

    // 一次性定时器：1 秒后触发，session=1
    wheel.timeout(handle, Duration::from_secs(1), 1);

    // 重复定时器：每 500ms 触发，session=2
    let timer_id = wheel.interval(handle, Duration::from_millis(500), 2);

    // 取消定时器
    // wheel.cancel(timer_id);

    self.timer = Some(wheel);
    Ok(())
}

// 在 handle() 中处理定时器消息
async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
    if msg.msg_type == MessageType::Timer {
        match msg.session {
            1 => println!("one-shot timer fired!"),
            2 => println!("interval timer fired!"),
            _ => {}
        }
    }
    Ok(())
}
```

---

## 网络层（GateService）

`GateService` 监听 TCP 端口，将连接事件转发给业务服务：

```rust
use renet::{GateConfig, GateService, SocketEvent, SocketManager, MessageType};
use std::sync::Arc;

struct GameService {
    socket_mgr: Option<Arc<SocketManager>>,
}

#[async_trait]
impl Service for GameService {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        let mgr = SocketManager::new(ctx.registry().clone());
        self.socket_mgr = Some(Arc::clone(&mgr));

        let handle = ctx.handle();
        tokio::spawn(async move {
            mgr.listen("0.0.0.0:8888", handle).await.unwrap();
        });
        Ok(())
    }

    async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
        if msg.msg_type != MessageType::Socket {
            return Ok(());
        }
        let event = SocketEvent::from_bytes(&msg.data).unwrap();
        match event {
            SocketEvent::Connected { conn_id, addr } => {
                println!("client {} connected from {}", conn_id, addr);
                // 发送欢迎消息
                if let Some(mgr) = &self.socket_mgr {
                    mgr.send(conn_id, "Welcome!\n".into()).await;
                }
            }
            SocketEvent::Data { conn_id, data } => {
                // echo 回去
                if let Some(mgr) = &self.socket_mgr {
                    mgr.send(conn_id, data.into()).await;
                }
            }
            SocketEvent::Disconnected { conn_id } => {
                println!("client {} disconnected", conn_id);
            }
            SocketEvent::Error { conn_id, msg } => {
                eprintln!("conn {} error: {}", conn_id, msg);
            }
        }
        Ok(())
    }
}
```

---

## 集群（ClusterService）

多节点部署时，使用 `ClusterService` 管理节点间通信：

```rust
use renet::{ClusterConfig, ClusterNode, ClusterService};

// 节点 1
let cluster = ClusterService::new(ClusterConfig {
    node_id: 1,
    listen_addr: "0.0.0.0:9001".to_string(),
    peers: vec![
        ClusterNode { node_id: 2, addr: "192.168.1.2:9001".to_string() },
    ],
});
let cluster_handle = engine.spawn(cluster)?;

// 节点 2 上的服务可以通过 ClusterService 接收来自节点 1 的消息
// 消息格式与本地消息相同，ClusterService 自动路由
```

---

## 完整示例

### 聊天室服务器

```rust
use async_trait::async_trait;
use renet::prelude::*;
use renet::{SocketEvent, SocketManager, MessageType};
use std::{collections::HashMap, sync::Arc};

struct ChatServer {
    socket_mgr: Option<Arc<SocketManager>>,
    clients: HashMap<u32, String>, // conn_id -> nickname
}

#[async_trait]
impl Service for ChatServer {
    async fn init(&mut self, ctx: &Context) -> CoreResult<()> {
        let mgr = SocketManager::new(ctx.registry().clone());
        self.socket_mgr = Some(Arc::clone(&mgr));
        let handle = ctx.handle();
        tokio::spawn(async move {
            mgr.listen("0.0.0.0:8888", handle).await.unwrap();
        });
        println!("ChatServer listening on :8888");
        Ok(())
    }

    async fn handle(&mut self, _ctx: &Context, msg: Message) -> CoreResult<()> {
        let Some(event) = SocketEvent::from_bytes(&msg.data) else { return Ok(()); };
        let Some(mgr) = &self.socket_mgr else { return Ok(()); };

        match event {
            SocketEvent::Connected { conn_id, addr } => {
                self.clients.insert(conn_id, format!("user_{}", conn_id));
                let welcome = format!("Welcome! You are user_{}\n", conn_id);
                mgr.send(conn_id, welcome.into()).await;
                self.broadcast(mgr, conn_id, &format!("user_{} joined\n", conn_id)).await;
            }
            SocketEvent::Data { conn_id, data } => {
                let text = String::from_utf8_lossy(&data).trim().to_string();
                let nick = self.clients.get(&conn_id).cloned().unwrap_or_default();
                let broadcast = format!("[{}]: {}\n", nick, text);
                self.broadcast(mgr, conn_id, &broadcast).await;
            }
            SocketEvent::Disconnected { conn_id } => {
                self.clients.remove(&conn_id);
                self.broadcast(mgr, conn_id, &format!("user_{} left\n", conn_id)).await;
            }
            _ => {}
        }
        Ok(())
    }
}

impl ChatServer {
    async fn broadcast(&self, mgr: &Arc<SocketManager>, from: u32, msg: &str) {
        for (&conn_id, _) in &self.clients {
            if conn_id != from {
                mgr.send(conn_id, msg.to_string().into()).await;
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let engine = Engine::new();
    engine.spawn(ChatServer {
        socket_mgr: None,
        clients: HashMap::new(),
    })?;
    tokio::signal::ctrl_c().await?;
    Ok(())
}
```

---

## 性能测试

见 `benches/` 目录，运行：

```bash
cargo bench -p renet
```

测试项目：
- **消息吞吐量**：单服务每秒可处理消息数
- **RPC 延迟**：call/response 往返延迟
- **定时器精度**：时间轮触发精度

---

## 依赖库

| 库 | 版本 | 用途 |
|----|------|------|
| **tokio** | 1.x | 异步运行时、TCP 网络、定时器 |
| **dashmap** | 6.x | 并发 HashMap（服务注册表） |
| **bytes** | 1.x | 高效字节缓冲区 |
| **async-trait** | 0.1 | 异步 trait 支持 |
| **serde** | 1.x | 序列化框架 |
| **bincode** | 2.x | 二进制序列化（集群通信） |
| **serde_json** | 1.x | JSON 序列化（Socket 事件） |
| **parking_lot** | 0.12 | 高性能 Mutex/RwLock |
| **tracing** | 0.1 | 结构化日志 |
| **thiserror** | 2.x | 错误类型定义 |
| **anyhow** | 1.x | 错误传播 |
