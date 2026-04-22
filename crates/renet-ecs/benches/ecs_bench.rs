//! ECS 压力测试
//!
//! 对比 renet-ecs 与 hecs（成熟的 Rust ECS 库）的性能：
//! 1. Entity 创建（spawn）
//! 2. 不可变查询（iterate）
//! 3. 可变查询（iterate_mut）
//! 4. Entity 删除（despawn）
//! 5. 混合场景（spawn + query + despawn）

use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};

// ── 共用 Component 定义 ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Debug, Clone, Copy)]
struct Velocity {
    x: f32,
    y: f32,
}

#[derive(Debug, Clone, Copy)]
struct Health {
    current: f32,
    max: f32,
}

// ═══════════════════════════════════════════════════════════════════════════════
// renet-ecs benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

mod renet_bench {
    use super::*;
    use renet_ecs::{Ref2, World};

    pub fn spawn(n: usize) -> World {
        let mut world = World::new();
        for i in 0..n {
            world
                .spawn()
                .with(Position {
                    x: i as f32,
                    y: i as f32 * 0.5,
                })
                .with(Velocity {
                    x: 1.0,
                    y: 0.5,
                })
                .with(Health {
                    current: 100.0,
                    max: 100.0,
                })
                .build();
        }
        world
    }

    pub fn iterate_immut(world: &World) -> f32 {
        let mut sum = 0.0f32;
        world.query::<Ref2<Position, Velocity>>().for_each(|(pos, vel)| {
            sum += pos.x * vel.x + pos.y * vel.y;
        });
        sum
    }

    pub fn iterate_mut(world: &mut World) {
        // 使用 query_mut 直接原地修改（无需 collect）
        world.query_mut::<renet_ecs::MutRef<Position, Velocity>>().for_each(|(pos, vel)| {
            pos.x += vel.x;
            pos.y += vel.y;
        });
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// hecs benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

mod hecs_bench {
    use super::*;

    pub fn spawn(n: usize) -> hecs::World {
        let mut world = hecs::World::new();
        for i in 0..n {
            world.spawn((
                Position {
                    x: i as f32,
                    y: i as f32 * 0.5,
                },
                Velocity { x: 1.0, y: 0.5 },
                Health {
                    current: 100.0,
                    max: 100.0,
                },
            ));
        }
        world
    }

    pub fn iterate_immut(world: &hecs::World) -> f32 {
        let mut sum = 0.0f32;
        for (_, (pos, vel)) in world.query::<(&Position, &Velocity)>().iter() {
            sum += pos.x * vel.x + pos.y * vel.y;
        }
        sum
    }

    pub fn iterate_mut(world: &mut hecs::World) {
        for (_, (pos, vel)) in world.query_mut::<(&mut Position, &Velocity)>() {
            pos.x += vel.x;
            pos.y += vel.y;
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Benchmark groups
// ═══════════════════════════════════════════════════════════════════════════════

fn bench_spawn(c: &mut Criterion) {
    let mut group = c.benchmark_group("spawn");
    group.warm_up_time(std::time::Duration::from_millis(500));
    group.measurement_time(std::time::Duration::from_secs(3));

    for n in [100usize, 1_000, 10_000, 100_000] {
        group.throughput(Throughput::Elements(n as u64));

        group.bench_with_input(BenchmarkId::new("renet-ecs", n), &n, |b, &n| {
            b.iter(|| black_box(renet_bench::spawn(n)));
        });

        group.bench_with_input(BenchmarkId::new("hecs", n), &n, |b, &n| {
            b.iter(|| black_box(hecs_bench::spawn(n)));
        });
    }
    group.finish();
}

fn bench_iterate_immut(c: &mut Criterion) {
    let mut group = c.benchmark_group("iterate_immut");
    group.warm_up_time(std::time::Duration::from_millis(500));
    group.measurement_time(std::time::Duration::from_secs(3));

    for n in [1_000usize, 10_000, 100_000] {
        group.throughput(Throughput::Elements(n as u64));

        let renet_world = renet_bench::spawn(n);
        group.bench_with_input(BenchmarkId::new("renet-ecs", n), &n, |b, _| {
            b.iter(|| black_box(renet_bench::iterate_immut(&renet_world)));
        });

        let hecs_world = hecs_bench::spawn(n);
        group.bench_with_input(BenchmarkId::new("hecs", n), &n, |b, _| {
            b.iter(|| black_box(hecs_bench::iterate_immut(&hecs_world)));
        });
    }
    group.finish();
}

fn bench_iterate_mut(c: &mut Criterion) {
    let mut group = c.benchmark_group("iterate_mut");
    group.warm_up_time(std::time::Duration::from_millis(500));
    group.measurement_time(std::time::Duration::from_secs(3));

    for n in [1_000usize, 10_000, 100_000] {
        group.throughput(Throughput::Elements(n as u64));

        group.bench_with_input(BenchmarkId::new("renet-ecs", n), &n, |b, &n| {
            let mut world = renet_bench::spawn(n);
            b.iter(|| renet_bench::iterate_mut(&mut world));
        });

        group.bench_with_input(BenchmarkId::new("hecs", n), &n, |b, &n| {
            let mut world = hecs_bench::spawn(n);
            b.iter(|| hecs_bench::iterate_mut(&mut world));
        });
    }
    group.finish();
}

criterion_group!(benches, bench_spawn, bench_iterate_immut, bench_iterate_mut);
criterion_main!(benches);
