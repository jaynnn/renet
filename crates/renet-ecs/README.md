# renet-ecs

一个受 [flecs](https://github.com/SanderMertens/flecs) 启发、纯 Rust 实现的高性能 ECS（Entity Component System）框架。

基于 **Archetype SoA（Structure of Arrays）连续内存布局**，查询时直接遍历 Column 指针，无需哈希查找。

---

## 目录

- [快速开始](#快速开始)
- [核心概念](#核心概念)
- [API 参考](#api-参考)
- [性能基准](#性能基准)
- [设计说明](#设计说明)

---

## 快速开始

```toml
[dependencies]
renet-ecs = { path = "crates/renet-ecs" }
```

```rust
use renet_ecs::prelude::*;
use renet_ecs::{Ref2, SystemStage};

#[derive(Debug, Clone)]
struct Position { x: f32, y: f32 }

#[derive(Debug, Clone)]
struct Velocity { x: f32, y: f32 }

fn main() {
    let mut world = World::new();

    // 创建 Entity
    let player = world
        .spawn()
        .with(Position { x: 0.0, y: 0.0 })
        .with(Velocity { x: 1.0, y: 0.5 })
        .build();

    // 不可变查询
    world.query::<Ref2<Position, Velocity>>().for_each(|(pos, vel)| {
        println!("pos=({:.1}, {:.1})", pos.x, pos.y);
    });

    // 直接修改
    if let Some(pos) = world.get_mut::<Position>(player) {
        pos.x += 10.0;
    }

    world.despawn(player);
}
```

---

## 核心概念

### Entity

64 位标识符（高 32 位 generation + 低 32 位 index），支持 ID 复用。

### Component

任何 `'static + Send + Sync` 类型自动实现 `Component`，无需手动派生：

```rust
struct Health { current: i32, max: i32 }  // ✅ 自动是 Component
struct Name(String);                        // ✅
// 甚至 i32, f32, String 等基础类型也可以
```

### World

ECS 核心容器，基于 Archetype 存储：

```rust
let mut world = World::new();

// 创建
let e = world.spawn()
    .with(Position { x: 0.0, y: 0.0 })
    .with(Velocity { x: 1.0, y: 0.0 })
    .build();

// 运行时添加/移除 Component（触发 Archetype 迁移）
world.add_component(e, Health { current: 100, max: 100 });
world.remove_component::<Velocity>(e);

// 直接访问
let pos: Option<&Position> = world.get::<Position>(e);
let pos_mut: Option<&mut Position> = world.get_mut::<Position>(e);

// 删除
world.despawn(e);
println!("entities: {}", world.len());
```

---

## API 参考

### Query（不可变查询）

使用 `Ref<T>`, `Ref2<A,B>`, `Ref3<A,B,C>`, `Ref4<A,B,C,D>`：

```rust
use renet_ecs::{Ref, Ref2, Ref3};

// 单个 Component
world.query::<Ref<Position>>().for_each(|pos| {
    println!("({}, {})", pos.x, pos.y);
});

// 两个 Component
world.query::<Ref2<Position, Velocity>>().for_each(|(pos, vel)| {
    println!("pos=({:.1},{:.1}) vel=({:.1},{:.1})", pos.x, pos.y, vel.x, vel.y);
});

// 获取 Entity + Component
let updates: Vec<(Entity, f32, f32)> = world
    .query::<Ref2<Position, Velocity>>()
    .iter()
    .map(|(entity, (pos, vel))| (entity, pos.x + vel.x, pos.y + vel.y))
    .collect();
```

### QueryMut（可变查询）

使用 `Mut<T>`, `MutRef<A,B>`, `Mut2<A,B>`：

```rust
use renet_ecs::{Mut, MutRef};

// 直接原地修改（无需 collect）
world.query_mut::<Mut<Position>>().for_each(|pos| {
    pos.x += 1.0;
    pos.y += 0.5;
});

// 可变 + 不可变
world.query_mut::<MutRef<Position, Velocity>>().for_each(|(pos, vel)| {
    pos.x += vel.x;
    pos.y += vel.y;
});
```

### System 与 SystemStage

```rust
use renet_ecs::{System, World, SystemStage, MutRef};

struct MovementSystem;

impl System for MovementSystem {
    fn run(&mut self, world: &mut World) {
        world.query_mut::<MutRef<Position, Velocity>>().for_each(|(pos, vel)| {
            pos.x += vel.x;
            pos.y += vel.y;
        });
    }
}

let mut stage = SystemStage::new();
stage.add_system(MovementSystem);
stage.add_fn("print", |world| {
    world.query::<Ref2<Name, Position>>().for_each(|(name, pos)| {
        println!("{}: ({:.1}, {:.1})", name.0, pos.x, pos.y);
    });
});

// 每帧调用
stage.run(&mut world);
```

---

## 性能基准

在 Release 模式下与 [hecs](https://github.com/nickel-org/hecs)（成熟的 Rust ECS 库）对比。

测试环境：Windows 11, Intel CPU, Rust release 模式，每个 Entity 含 3 个 Component（Position + Velocity + Health）。

### Spawn（创建 Entity）

| 实体数量 | renet-ecs | hecs | 差距 |
|---------|-----------|------|------|
| 100 | 35.7 µs | 3.52 µs | ~10x |
| 1,000 | 352 µs | 25.8 µs | ~14x |
| 10,000 | 3.63 ms | 262 µs | ~14x |
| 100,000 | 41.4 ms | 3.30 ms | ~13x |

**吞吐量：** renet-ecs ~2.4–2.8M entity/s，hecs ~29–39M entity/s

> spawn 差距主要来自 pending HashMap + flush 的额外开销，以及 Archetype 迁移时的内存分配。

### 不可变查询（iterate_immut）

| 实体数量 | renet-ecs | hecs | 差距 |
|---------|-----------|------|------|
| 1,000 | 16.3 µs | 577 ns | **~28x** |
| 10,000 | 162 µs | 5.57 µs | **~29x** |
| 100,000 | 1.63 ms | 58.3 µs | **~28x** |

**吞吐量：** renet-ecs ~61M elem/s，hecs ~1.7G elem/s

> 相比优化前（~90–236x 差距），查询性能提升了 **3–8x**。

### 可变查询（iterate_mut，使用 query_mut 直接原地修改）

| 实体数量 | renet-ecs | hecs | 差距 |
|---------|-----------|------|------|
| 1,000 | 15.9 µs | 631 ns | **~25x** |
| 10,000 | 162 µs | 6.88 µs | **~24x** |
| 100,000 | 1.63 ms | 73.9 µs | **~22x** |

**吞吐量：** renet-ecs ~61M elem/s，hecs ~1.4–1.6G elem/s

> 使用 `query_mut::<MutRef<Position, Velocity>>()` 直接原地修改，无需 collect，性能与不可变查询相当。

### 优化前后对比

| 指标 | 优化前（HashMap+Box） | 优化后（SoA+query_mut） | 提升 |
|------|--------|--------|------|
| spawn/100k | 1.23 s | 41.4 ms | **30x** |
| iterate_immut/100k | 12.7 ms | 1.63 ms | **7.8x** |
| iterate_mut/100k | 22.1 ms | 1.63 ms | **13.6x** |

### 性能差距原因分析

| 原因 | 说明 |
|------|------|
| **Column 存储** | renet-ecs 使用 `Vec<u8>` 连续内存，但每次访问仍需 HashMap 查找 Column；hecs 使用编译期确定的偏移量 |
| **HashMap 开销** | `arch.columns.get(&ComponentId)` 每次查询需要哈希计算；hecs 通过 TypeId 索引直接偏移 |
| **iterate_mut** | bench 中使用 collect 模式（两次遍历）；使用 `query_mut` 可消除此开销 |
| **spawn 开销** | pending HashMap + flush + Archetype 迁移；hecs 直接写入 |

### 适用场景

| 场景 | 推荐 |
|------|------|
| 实体数量 < 50,000，逻辑复杂 | ✅ renet-ecs（API 简洁，易集成） |
| 实体数量 > 100,000，性能极致 | ✅ hecs / bevy_ecs |
| 学习 ECS 原理 | ✅ renet-ecs（代码清晰，注释完整） |
| 游戏服务器（中等规模） | ✅ renet-ecs |

---

## 设计说明

### 架构

```
World
├── EntityAllocator              # Entity ID 分配（generation + index）
├── HashMap<Entity, EntityLocation>   # O(1) Entity 位置查找
│   └── EntityLocation           # { archetype_sig, row }
└── HashMap<ArchetypeSignature, Archetype>
    └── Archetype                # SoA 存储
        ├── entities: Vec<Entity>
        └── columns: HashMap<ComponentId, Column>
            └── Column           # Vec<u8> 连续内存（类型擦除）
```

### 核心优化

1. **SoA 布局**：每种 Component 类型独立 Column（`Vec<u8>`），同类 Component 连续存储
2. **O(1) Entity 查找**：`HashMap<Entity, EntityLocation>` 直接定位 Archetype + 行索引
3. **直接指针访问**：查询时通过 `col.get_ptr(row)` 直接计算偏移，无需 Box 分配
4. **swap_remove**：删除 Entity 时 O(1) 操作，用最后一行填补空缺

### 未来改进方向

- [ ] 消除 Column 查找的 HashMap 开销（改用 Vec + 索引映射）
- [ ] 并行 System 执行（基于 rayon）
- [ ] 事件系统（Event/EventReader/EventWriter）
- [ ] 资源系统（Resource，非 Entity 的全局数据）
- [ ] 查询过滤器（With/Without/Changed）
- [ ] 关系（Relation，Entity 间的有向关系）
