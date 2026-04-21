//! RPC 延迟基准测试
//!
//! 测量：
//! 1. 单次 RPC call/response 往返延迟
//! 2. 串行 RPC 吞吐量（连续发起 N 次 call）
//! 3. 并发 RPC 吞吐量（同时发起 N 个 call）

use std::time::Duration;

use async_trait::async_trait;
use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use renet::prelude::*;

// ── Echo RPC 服务（收到请求立即回复）────────────────────────────────────────

struct EchoRpcService;

#[async_trait]
impl Service for EchoRpcService {
    async fn handle(&mut self, ctx: &Context, msg: Message) -> CoreResult<()> {
        if msg.session != 0 {
            ctx.ret(&msg, msg.data.clone())?;
        }
        Ok(())
    }
}

// ── Bench 1: 单次 RPC 延迟 ───────────────────────────────────────────────────

fn bench_single_rpc_latency(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();

    // 预先创建 engine 和服务，避免每次迭代都重建
    let (engine, echo_handle) = rt.block_on(async {
        let engine = Engine::new();
        let handle = engine.spawn(EchoRpcService).unwrap();
        // 等待服务初始化
        tokio::time::sleep(Duration::from_millis(10)).await;
        (engine, handle)
    });

    // 获取 registry，直接构造临时 caller
    let registry = engine.registry().clone();

    c.bench_function("single_rpc_roundtrip", |b| {
        b.to_async(&rt).iter(|| {
            let reg = registry.clone();
            async move {
                // 直接通过 registry 发送 RPC 请求并等待响应
                let (resp_tx, resp_rx) = tokio::sync::mpsc::channel(1);
                let caller = reg.register_async(
                    tokio::sync::mpsc::channel(1).0,
                    resp_tx,
                );

                let session = 42u32;
                let msg = Message::request(caller, echo_handle, session, "ping");
                reg.send(msg).unwrap();

                // 等待响应
                let mut rx = resp_rx;
                let resp = tokio::time::timeout(Duration::from_secs(1), rx.recv())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(resp.session, session);
                reg.unregister(caller);
            }
        });
    });
}

// ── Bench 2: 串行 RPC 吞吐量 ─────────────────────────────────────────────────

fn bench_serial_rpc_throughput(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();

    let mut group = c.benchmark_group("serial_rpc");

    for n in [10u64, 100, 1000] {
        group.throughput(Throughput::Elements(n));
        group.bench_with_input(BenchmarkId::new("calls", n), &n, |b, &count| {
            b.to_async(&rt).iter(|| async move {
                let engine = Engine::new();
                let echo_handle = engine.spawn(EchoRpcService).unwrap();
                tokio::time::sleep(Duration::from_millis(5)).await;

                let registry = engine.registry().clone();
                let (resp_tx, resp_rx) = tokio::sync::mpsc::channel(count as usize + 1);
                let caller = registry.register_async(
                    tokio::sync::mpsc::channel(1).0,
                    resp_tx,
                );

                let mut rx = resp_rx;
                for i in 0..count {
                    let session = i as u32 + 1;
                    let msg = Message::request(caller, echo_handle, session, "data");
                    registry.send(msg).unwrap();

                    // 等待本次响应
                    let resp = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(resp.session, session);
                }
                registry.unregister(caller);
            });
        });
    }
    group.finish();
}

// ── Bench 3: 并发 RPC 吞吐量 ─────────────────────────────────────────────────

fn bench_concurrent_rpc_throughput(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();

    let mut group = c.benchmark_group("concurrent_rpc");

    for n in [10u64, 100, 1000] {
        group.throughput(Throughput::Elements(n));
        group.bench_with_input(BenchmarkId::new("concurrent_calls", n), &n, |b, &count| {
            b.to_async(&rt).iter(|| async move {
                let engine = Engine::new();
                let echo_handle = engine.spawn(EchoRpcService).unwrap();
                tokio::time::sleep(Duration::from_millis(5)).await;

                let registry = engine.registry().clone();
                let (resp_tx, mut resp_rx) = tokio::sync::mpsc::channel(count as usize + 1);
                let caller = registry.register_async(
                    tokio::sync::mpsc::channel(1).0,
                    resp_tx,
                );

                // 一次性发出所有请求
                for i in 0..count {
                    let session = i as u32 + 1;
                    let msg = Message::request(caller, echo_handle, session, "data");
                    registry.send(msg).unwrap();
                }

                // 收集所有响应
                let mut received = 0u64;
                while received < count {
                    tokio::time::timeout(Duration::from_secs(5), resp_rx.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    received += 1;
                }
                registry.unregister(caller);
            });
        });
    }
    group.finish();
}

// ── 空服务（用于占位）────────────────────────────────────────────────────────

struct NullService;

#[async_trait]
impl Service for NullService {
    async fn handle(&mut self, _ctx: &Context, _msg: Message) -> CoreResult<()> {
        Ok(())
    }
}

criterion_group!(
    benches,
    bench_single_rpc_latency,
    bench_serial_rpc_throughput,
    bench_concurrent_rpc_throughput,
);
criterion_main!(benches);
