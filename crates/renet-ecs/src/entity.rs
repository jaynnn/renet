//! Entity 模块

use crate::archetype::ArchetypeSignature;

/// Entity 标识符（u64：高32位 generation，低32位 index）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Entity(pub u64);

impl Entity {
    pub fn index(self) -> u32 {
        self.0 as u32
    }
    pub fn generation(self) -> u32 {
        (self.0 >> 32) as u32
    }
    fn new(index: u32, generation: u32) -> Self {
        Self(((generation as u64) << 32) | (index as u64))
    }
}

/// Entity 在 World 中的位置（Archetype 签名 + 行索引）
#[derive(Debug, Clone)]
pub(crate) struct EntityLocation {
    pub archetype_sig: ArchetypeSignature,
    pub row: usize,
}

/// Entity 分配器
pub(crate) struct EntityAllocator {
    next_index: u32,
    free: Vec<(u32, u32)>, // (index, generation)
}

impl EntityAllocator {
    pub fn new() -> Self {
        Self { next_index: 0, free: Vec::new() }
    }

    pub fn allocate(&mut self) -> Entity {
        if let Some((index, gen)) = self.free.pop() {
            Entity::new(index, gen)
        } else {
            let index = self.next_index;
            self.next_index += 1;
            Entity::new(index, 0)
        }
    }

    pub fn free(&mut self, entity: Entity) {
        self.free.push((entity.index(), entity.generation() + 1));
    }
}

/// EntityBuilder — 链式添加 Component
pub struct EntityBuilder<'w> {
    pub(crate) entity: Entity,
    pub(crate) world: &'w mut crate::world::World,
}

impl<'w> EntityBuilder<'w> {
    pub fn with<T: crate::component::Component>(self, component: T) -> Self {
        self.world.pending_add_component(self.entity, component);
        self
    }

    pub fn build(self) -> Entity {
        self.world.flush_pending(self.entity);
        self.entity
    }
}
