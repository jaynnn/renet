//! Archetype 模块 — SoA 连续内存布局
//!
//! 每个 Archetype 存储具有相同 Component 组合的所有 Entity。
//! 每种 Component 类型对应一个 Column（连续 Vec<u8>），实现 SoA 布局。

use std::collections::HashMap;

use crate::{
    component::{Column, Component, ComponentId},
    entity::Entity,
};

/// Archetype 签名（排序后的 ComponentId 集合）
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchetypeSignature(pub Vec<ComponentId>);

impl ArchetypeSignature {
    pub fn new(mut components: Vec<ComponentId>) -> Self {
        components.sort();
        Self(components)
    }

    #[inline]
    pub fn contains(&self, id: ComponentId) -> bool {
        self.0.binary_search(&id).is_ok()
    }

    #[inline]
    pub fn matches(&self, required: &[ComponentId]) -> bool {
        required.iter().all(|id| self.contains(*id))
    }
}

/// Archetype — SoA 存储
///
/// - `entities`: Entity 列表（与各 Column 行对齐）
/// - `columns`: ComponentId -> Column（连续内存）
pub struct Archetype {
    pub signature: ArchetypeSignature,
    /// Entity 列表，index 与 columns 中的行对齐
    pub entities: Vec<Entity>,
    /// ComponentId -> Column
    pub columns: HashMap<ComponentId, Column>,
}

impl Archetype {
    pub fn new(signature: ArchetypeSignature) -> Self {
        Self {
            signature,
            entities: Vec::new(),
            columns: HashMap::new(),
        }
    }

    /// 注册一个 Component 类型（必须在 push 前调用）
    pub fn register_column<T: Component>(&mut self) {
        let id = ComponentId::of::<T>();
        self.columns.entry(id).or_insert_with(|| Column::new::<T>());
    }

    /// 追加一行（Entity + 对应 Component 值）
    /// 调用方必须保证所有 Column 都已 push 对应值
    pub fn push_entity(&mut self, entity: Entity) {
        self.entities.push(entity);
    }

    /// 向指定 Column 追加值
    pub fn push_component<T: Component>(&mut self, value: T) {
        let id = ComponentId::of::<T>();
        if let Some(col) = self.columns.get_mut(&id) {
            col.push(value);
        }
    }

    /// 获取 Entity 在此 Archetype 中的行索引
    #[inline]
    pub fn entity_index(&self, entity: Entity) -> Option<usize> {
        self.entities.iter().position(|&e| e == entity)
    }

    /// swap_remove 一行（删除 Entity）
    /// 返回被移到该位置的 Entity（如果有）
    pub fn swap_remove(&mut self, index: usize) -> Option<Entity> {
        let last = self.entities.len().saturating_sub(1);
        // drop 并 swap_remove 所有 column
        for col in self.columns.values_mut() {
            col.swap_remove_drop(index);
        }
        self.entities.swap_remove(index);
        if index < self.entities.len() {
            Some(self.entities[index])
        } else {
            None
        }
    }

    /// 获取 Column 不可变引用
    #[inline]
    pub fn column<T: Component>(&self) -> Option<&Column> {
        self.columns.get(&ComponentId::of::<T>())
    }

    /// 获取 Column 可变引用
    #[inline]
    pub fn column_mut<T: Component>(&mut self) -> Option<&mut Column> {
        self.columns.get_mut(&ComponentId::of::<T>())
    }

    /// 获取指定行、指定类型的 Component 不可变引用
    #[inline]
    pub fn get<T: Component>(&self, index: usize) -> Option<&T> {
        self.columns.get(&ComponentId::of::<T>()).map(|col| col.get::<T>(index))
    }

    /// 获取指定行、指定类型的 Component 可变引用
    #[inline]
    pub fn get_mut<T: Component>(&mut self, index: usize) -> Option<&mut T> {
        self.columns.get_mut(&ComponentId::of::<T>()).map(|col| col.get_mut::<T>(index))
    }

    /// 行数
    #[inline]
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }
}
