//! System 模块
//!
//! System 是处理 Entity 和 Component 的逻辑单元。

use crate::World;

/// System trait
///
/// 实现此 trait 以定义游戏逻辑。
pub trait System: Send + Sync {
    /// 系统名称（用于调试）
    fn name(&self) -> &str {
        std::any::type_name::<Self>()
    }

    /// 执行系统逻辑（可变访问 World）
    fn run(&mut self, world: &mut World);
}

/// 函数式 System（将闭包包装为 System）
pub struct FnSystem<F>
where
    F: FnMut(&mut World) + Send + Sync,
{
    name: String,
    func: F,
}

impl<F> FnSystem<F>
where
    F: FnMut(&mut World) + Send + Sync,
{
    pub fn new(name: impl Into<String>, func: F) -> Self {
        Self {
            name: name.into(),
            func,
        }
    }
}

impl<F> System for FnSystem<F>
where
    F: FnMut(&mut World) + Send + Sync,
{
    fn name(&self) -> &str {
        &self.name
    }

    fn run(&mut self, world: &mut World) {
        (self.func)(world);
    }
}

/// System 调度阶段
///
/// 类似 bevy 的 SystemStage，用于组织 System 执行顺序。
pub struct SystemStage {
    systems: Vec<Box<dyn System>>,
}

impl SystemStage {
    pub fn new() -> Self {
        Self {
            systems: Vec::new(),
        }
    }

    /// 添加 System
    pub fn add_system(&mut self, system: impl System + 'static) -> &mut Self {
        self.systems.push(Box::new(system));
        self
    }

    /// 添加函数式 System
    pub fn add_fn<F>(&mut self, name: impl Into<String>, func: F) -> &mut Self
    where
        F: FnMut(&mut World) + Send + Sync + 'static,
    {
        self.systems.push(Box::new(FnSystem::new(name, func)));
        self
    }

    /// 执行所有 System（顺序执行）
    pub fn run(&mut self, world: &mut World) {
        for system in &mut self.systems {
            system.run(world);
        }
    }
}

impl Default for SystemStage {
    fn default() -> Self {
        Self::new()
    }
}
