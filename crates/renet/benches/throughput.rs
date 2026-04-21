//! 消息吞吐量基准测试
//!
//! 测量：
//! 1. 单服务消息吞吐量（每秒处理消息数）
//! 2. 多服务并发消息吞吐量
//! 3. 服务注册性能

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use std::time::Duration;

use async_trait::async_trait;
use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use renet::prelude::*;

// ── 计数服务（接收消息并计数）────────────────────────────────────────────────

struct CounterService {
    count: Arc<AtomicU64>,
}

#[async_trait]
impl Service for CounterService {
    async fn handle(&mut self, _ctx: &Context, _msg: Message) -> CoreResult<()> {
        self.count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

/// 分批发送消息，避免队列溢出
async fn send_batch(engine: &Engine, handle: ServiceHandle, total: u64, batch: u64) {
    let mut sent = 0u64;
    while sent < total {
        let this_batch = (total - sent).min(batch);
        for _ in 0..this_batch {
            // 如果队列满则 yield 等待消费
            loop {
                match engine.send_text(handle, "x") {
                    Ok(_) => break,
                    Err(_) => tokio::task::yield_now().await,
                }
            }
        }
        sent += this_batch;
        tokio::task::yield_now().await;
    }
}

// ── Bench 1: 单服务消息吞吐量 ─────────────────────────────────────────────────

fn bench_single_service_throughput(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();

    let mut group = c.benchmark_group("message_throughput");
    group.warm_up_time(Duration::from_millis(500));
    group.measurement_time(Duration::from_secs(3));

    for msg_count in [1_000u64, 10_000, 100_000] {
        group.throughput(Throughput::Elements(msg_count));
        group.bench_with_input(
            BenchmarkId::new("single_service", msg_count),
            &msg_count,
            |b, &n| {
                b.to_async(&rt).iter(|| async move {
                    let engine = Engine::new();
                    let counter = Arc::new(AtomicU64::new(0));
                    let handle = engine
                        .spawn(CounterService {
                            count: Arc::clone(&counter),
                        })
                        .unwrap();

                    // 分批发送，避免队列溢出
                    send_batch(&engine, handle, n, 2048).await;

                    // 等待所有消息处理完成
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
                    loop {
                        if counter.load(Ordering::Relaxed) >= n {
                            break;
                        }
                        if tokio::time::Instant::now() > deadline {
                            panic!("timeout: processed {}/{}", counter.load(Ordering::Relaxed), n);
                        }
                        tokio::task::yield_now().await;
                    }
                });
            },
        );
    }
    group.finish();
}

// ── Bench 2: 多服务并发吞吐量 ─────────────────────────────────────────────────

fn bench_multi_service_throughput(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();

    let mut group = c.benchmark_group("multi_service_throughput");
    group.warm_up_time(Duration::from_millis(500));
    group.measurement_time(Duration::from_secs(3));

    for service_count in [4u64, 8, 16] {
        let msg_per_service = 5_000u64;
        let total = service_count * msg_per_service;
        group.throughput(Throughput::Elements(total));
        group.bench_with_input(
            BenchmarkId::new("services", service_count),
            &service_count,
            |b, &n| {
                b.to_async(&rt).iter(|| async move {
                    let engine = Engine::new();
                    let total_count = Arc::new(AtomicU64::new(0));
                    let mut handles = Vec::new();

                    for _ in 0..n {
                        let h = engine
                            .spawn(CounterService {
                                count: Arc::clone(&total_count),
                            })
                            .unwrap();
                        handles.push(h);
                    }

                    // 向每个服务分批发送消息
                    let mut tasks = Vec::new();
                    for &h in &handles {
                        let e = engine.registry().clone();
                        tasks.push(tokio::spawn(async move {
                            for _ in 0..msg_per_service {
                                loop {
                                    let msg = Message::new(0, h, MessageType::Text, "x");
                                    match e.send(msg) {
                                        Ok(_) => break,
                                        Err(_) => tokio::task::yield_now().await,
                                    }
                                }
                            }
                        }));
                    }
                    for t in tasks {
                        t.await.unwrap();
                    }

                    // 等待完成
                    let expected = n * msg_per_service;
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
                    loop {
                        if total_count.load(Ordering::Relaxed) >= expected {
                            break;
                        }
                        if tokio::time::Instant::now() > deadline {
                            panic!("timeout");
                        }
                        tokio::task::yield_now().await;
                    }
                });
            },
        );
    }
    group.finish();
}

// ── Bench 3: 服务注册性能 ─────────────────────────────────────────────────────

fn bench_service_spawn(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();

    c.bench_function("service_spawn_100", |b| {
        b.to_async(&rt).iter(|| async {
            let engine = Engine::new();
            for _ in 0..100 {
                engine
                    .spawn(CounterService {
                        count: Arc::new(AtomicU64::new(0)),
                    })
                    .unwrap();
            }
        });
    });
}

criterion_group!(
    benches,
    bench_single_service_throughput,
    bench_multi_service_throughput,
    bench_service_spawn,
);
criterion_main!(benches);
