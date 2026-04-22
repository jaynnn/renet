//! 基础 ECS 示例
//!
//! 演示：
//! - 创建 Entity 并添加 Component
//! - 不可变查询（Ref/Ref2/Ref3）和可变查询（query_mut）
//! - 使用 System 和 SystemStage 处理游戏逻辑
//!
//! 运行：cargo run --example basic -p renet-ecs

use renet_ecs::prelude::*;
use renet_ecs::{Ref, Ref2, Ref3, SystemStage};

// ── Component 定义 ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Debug, Clone)]
struct Velocity {
    x: f32,
    y: f32,
}

#[derive(Debug, Clone)]
struct Health {
    current: i32,
    max: i32,
}

#[derive(Debug, Clone)]
struct Name(String);

// ── System 定义 ──────────────────────────────────────────────────────────────

struct MovementSystem;

impl System for MovementSystem {
    fn run(&mut self, world: &mut World) {
        // 先收集需要更新的数据（不可变查询）
        let updates: Vec<(Entity, f32, f32)> = world
            .query::<Ref2<Position, Velocity>>()
            .iter()
            .map(|(entity, (pos, vel))| (entity, pos.x + vel.x, pos.y + vel.y))
            .collect();

        // 再应用更新（直接修改）
        for (entity, new_x, new_y) in updates {
            if let Some(pos) = world.get_mut::<Position>(entity) {
                pos.x = new_x;
                pos.y = new_y;
            }
        }
    }
}

// ── main ─────────────────────────────────────────────────────────────────────

fn main() {
    println!("=== renet-ecs Basic Example ===\n");

    let mut world = World::new();

    // 创建玩家实体
    let player = world
        .spawn()
        .with(Name("Player".to_string()))
        .with(Position { x: 0.0, y: 0.0 })
        .with(Velocity { x: 1.0, y: 0.5 })
        .with(Health { current: 100, max: 100 })
        .build();

    println!("Created player entity: {:?}", player);

    // 创建敌人实体
    let _enemy1 = world
        .spawn()
        .with(Name("Enemy1".to_string()))
        .with(Position { x: 10.0, y: 5.0 })
        .with(Velocity { x: -0.5, y: 0.0 })
        .with(Health { current: 50, max: 50 })
        .build();

    let enemy2 = world
        .spawn()
        .with(Name("Enemy2".to_string()))
        .with(Position { x: -5.0, y: 8.0 })
        .with(Velocity { x: 0.3, y: -0.2 })
        .build();

    println!("Created {} entities\n", world.len());

    // 查询：打印所有有名字的实体
    println!("--- All named entities ---");
    world.query::<Ref2<Name, Position>>().for_each(|(name, pos)| {
        println!("  {}: pos=({:.1}, {:.1})", name.0, pos.x, pos.y);
    });

    // 查询：打印所有有生命值的实体
    println!("\n--- Entities with health ---");
    world.query::<Ref2<Name, Health>>().for_each(|(name, hp)| {
        println!("  {}: HP={}/{}", name.0, hp.current, hp.max);
    });

    // 运行移动系统（3 帧）
    println!("\n--- Running movement system (3 frames) ---");
    let mut movement = MovementSystem;
    for frame in 1..=3 {
        movement.run(&mut world);
        println!("Frame {}:", frame);
        world
            .query::<Ref3<Name, Position, Velocity>>()
            .for_each(|(name, pos, vel)| {
                println!(
                    "  {}: pos=({:.1}, {:.1}) vel=({:.1}, {:.1})",
                    name.0, pos.x, pos.y, vel.x, vel.y
                );
            });
    }

    // 使用 SystemStage 组织多个 System
    println!("\n--- Using SystemStage ---");
    let mut stage = SystemStage::new();
    stage
        .add_system(MovementSystem)
        .add_fn("print_positions", |world| {
            world.query::<Ref2<Name, Position>>().for_each(|(name, pos)| {
                println!("  {}: ({:.1}, {:.1})", name.0, pos.x, pos.y);
            });
        });

    stage.run(&mut world);

    // 直接修改单个 Component
    println!("\n--- Direct component modification ---");
    if let Some(hp) = world.get_mut::<Health>(player) {
        hp.current -= 30;
        println!("Player took 30 damage");
    }
    if let Some(hp) = world.get::<Health>(player) {
        println!("Player HP: {}/{}", hp.current, hp.max);
    }

    // 删除实体
    println!("\n--- Despawning enemy2 ---");
    world.despawn(enemy2);
    println!("Remaining entities: {}", world.len());

    world.query::<Ref<Name>>().for_each(|name| {
        println!("  - {}", name.0);
    });

    println!("\n=== Example complete ===");
}
