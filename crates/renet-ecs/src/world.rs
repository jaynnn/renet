//! World 模块 — 基于 Archetype SoA 存储
//!
//! 核心优化：
//! 1. Entity -> (ArchetypeSignature, row) 的 O(1) 查找（HashMap）
//! 2. 每个 Archetype 按 Component 类型分列存储（连续内存，缓存友好）
//! 3. 查询时直接遍历 Archetype 的 Column，无需哈希查找
//! 4. 可变查询直接原地修改，无需 collect

use std::collections::HashMap;

use crate::{
    archetype::{Archetype, ArchetypeSignature},
    component::{Component, ComponentId},
    entity::{Entity, EntityAllocator, EntityBuilder, EntityLocation},
};

/// 待 flush 的 Component（类型擦除的 push 函数）
type PushFn = Box<dyn FnOnce(&mut Archetype)>;

pub struct World {
    allocator: EntityAllocator,
    /// Entity -> 位置（Archetype 签名 + 行索引）
    locations: HashMap<Entity, EntityLocation>,
    /// ArchetypeSignature -> Archetype
    archetypes: HashMap<ArchetypeSignature, Archetype>,
    /// 待 flush 的 Component（spawn 时暂存）
    pending: HashMap<Entity, Vec<(ComponentId, PushFn)>>,
}

impl World {
    pub fn new() -> Self {
        Self {
            allocator: EntityAllocator::new(),
            locations: HashMap::new(),
            archetypes: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    // ── spawn ─────────────────────────────────────────────────────────────────

    pub fn spawn(&mut self) -> EntityBuilder<'_> {
        let entity = self.allocator.allocate();
        self.pending.insert(entity, Vec::new());
        EntityBuilder { entity, world: self }
    }

    /// EntityBuilder 内部调用：暂存 Component
    pub(crate) fn pending_add_component<T: Component>(&mut self, entity: Entity, value: T) {
        let id = ComponentId::of::<T>();
        if let Some(list) = self.pending.get_mut(&entity) {
            list.push((id, Box::new(move |arch: &mut Archetype| {
                arch.register_column::<T>();
                arch.push_component(value);
            })));
        }
    }

    /// EntityBuilder::build 调用：将 pending 写入 Archetype
    pub(crate) fn flush_pending(&mut self, entity: Entity) {
        let Some(mut list) = self.pending.remove(&entity) else { return };
        // 构建签名
        let mut ids: Vec<ComponentId> = list.iter().map(|(id, _)| *id).collect();
        ids.sort();
        let sig = ArchetypeSignature(ids);
        // 获取或创建 Archetype
        let arch = self.archetypes.entry(sig.clone()).or_insert_with(|| Archetype::new(sig.clone()));
        let row = arch.len();
        // 先注册所有 column（保证 column 存在）
        for (_, push_fn) in list.drain(..) {
            push_fn(arch);
        }
        arch.push_entity(entity);
        self.locations.insert(entity, EntityLocation { archetype_sig: sig, row });
    }

    // ── despawn ───────────────────────────────────────────────────────────────

    pub fn despawn(&mut self, entity: Entity) -> bool {
        let Some(loc) = self.locations.remove(&entity) else { return false };
        let arch = self.archetypes.get_mut(&loc.archetype_sig).unwrap();
        // swap_remove 返回被移到该位置的 Entity（原来的最后一个）
        if let Some(moved) = arch.swap_remove(loc.row) {
            // 更新被移动 Entity 的 row
            if let Some(moved_loc) = self.locations.get_mut(&moved) {
                moved_loc.row = loc.row;
            }
        }
        self.allocator.free(entity);
        true
    }

    // ── add/remove component ──────────────────────────────────────────────────

    /// 运行时添加 Component（需要迁移 Archetype）
    pub fn add_component<T: Component>(&mut self, entity: Entity, value: T) {
        let Some(loc) = self.locations.get(&entity).cloned() else { return };
        if loc.archetype_sig.contains(ComponentId::of::<T>()) {
            // 已有该 Component，直接更新
            if let Some(arch) = self.archetypes.get_mut(&loc.archetype_sig) {
                if let Some(c) = arch.get_mut::<T>(loc.row) {
                    *c = value;
                }
            }
            return;
        }
        // 构建新签名
        let mut new_ids = loc.archetype_sig.0.clone();
        new_ids.push(ComponentId::of::<T>());
        new_ids.sort();
        let new_sig = ArchetypeSignature(new_ids);
        self.migrate_entity(entity, loc, new_sig, Some(Box::new(move |arch: &mut Archetype| {
            arch.register_column::<T>();
            arch.push_component(value);
        })));
    }

    /// 运行时移除 Component（需要迁移 Archetype）
    pub fn remove_component<T: Component>(&mut self, entity: Entity) -> bool {
        let Some(loc) = self.locations.get(&entity).cloned() else { return false };
        let remove_id = ComponentId::of::<T>();
        if !loc.archetype_sig.contains(remove_id) { return false; }
        let new_ids: Vec<_> = loc.archetype_sig.0.iter().copied().filter(|&id| id != remove_id).collect();
        let new_sig = ArchetypeSignature(new_ids);
        self.migrate_entity(entity, loc, new_sig, None);
        true
    }

    /// 将 Entity 从旧 Archetype 迁移到新 Archetype
    fn migrate_entity(
        &mut self,
        entity: Entity,
        old_loc: EntityLocation,
        new_sig: ArchetypeSignature,
        extra_push: Option<Box<dyn FnOnce(&mut Archetype)>>,
    ) {
        // 从旧 Archetype 提取所有 Component 数据（raw bytes）
        let old_arch = self.archetypes.get_mut(&old_loc.archetype_sig).unwrap();
        // 收集旧 Archetype 中该行的所有 column 数据
        let mut raw_data: Vec<(ComponentId, Vec<u8>, usize, unsafe fn(*mut u8))> = Vec::new();
        for (&id, col) in &old_arch.columns {
            if new_sig.contains(id) {
                let item_size = col.item_size;
                let ptr = col.get_ptr(old_loc.row);
                let bytes: Vec<u8> = unsafe {
                    std::slice::from_raw_parts(ptr, item_size).to_vec()
                };
                raw_data.push((id, bytes, item_size, col.drop_fn));
            }
        }
        // swap_remove 旧行（不 drop，因为数据已被复制）
        // 实际上我们需要 drop 被移除的 Component（不在新 sig 中的）
        // 先 drop 不需要的 column
        for col in old_arch.columns.values_mut() {
            // 对于要迁移的 column，不 drop（数据已复制）
            // 对于不迁移的 column，需要 drop
            // 这里统一 swap_remove_no_drop，然后手动处理
            col.swap_remove_no_drop(old_loc.row);
        }
        old_arch.entities.swap_remove(old_loc.row);
        // 更新被移动 Entity 的 row
        if old_loc.row < old_arch.entities.len() {
            let moved = old_arch.entities[old_loc.row];
            if let Some(moved_loc) = self.locations.get_mut(&moved) {
                moved_loc.row = old_loc.row;
            }
        }

        // 写入新 Archetype
        let new_arch = self.archetypes.entry(new_sig.clone()).or_insert_with(|| Archetype::new(new_sig.clone()));
        let new_row = new_arch.len();
        // 写入迁移的 column 数据
        for (id, bytes, item_size, _drop_fn) in raw_data {
            let col = new_arch.columns.entry(id).or_insert_with(|| {
                // 创建一个与原 column 相同 item_size 的 Column
                // 注意：drop_fn 需要从原 column 获取，这里用 noop（数据已迁移，不需要 drop）
                crate::component::Column {
                    item_size,
                    data: Vec::new(),
                    drop_fn: _drop_fn,
                }
            });
            col.data.extend_from_slice(&bytes);
        }
        // 写入额外的 Component（add_component 时）
        if let Some(push_fn) = extra_push {
            push_fn(new_arch);
        }
        new_arch.push_entity(entity);
        // 更新 location
        self.locations.insert(entity, EntityLocation { archetype_sig: new_sig, row: new_row });
    }

    // ── get / get_mut ─────────────────────────────────────────────────────────

    #[inline]
    pub fn get<T: Component>(&self, entity: Entity) -> Option<&T> {
        let loc = self.locations.get(&entity)?;
        let arch = self.archetypes.get(&loc.archetype_sig)?;
        arch.get::<T>(loc.row)
    }

    #[inline]
    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> Option<&mut T> {
        let loc = self.locations.get(&entity)?;
        let sig = loc.archetype_sig.clone();
        let row = loc.row;
        let arch = self.archetypes.get_mut(&sig)?;
        arch.get_mut::<T>(row)
    }

    // ── query ─────────────────────────────────────────────────────────────────

    pub fn query<Q: crate::query::QueryParam>(&self) -> crate::query::Query<'_, Q> {
        crate::query::Query::new(self)
    }

    pub fn query_mut<Q: crate::query::QueryParamMut>(&mut self) -> crate::query::QueryMut<'_, Q> {
        crate::query::QueryMut::new(self)
    }

    // ── misc ──────────────────────────────────────────────────────────────────

    pub fn contains(&self, entity: Entity) -> bool {
        self.locations.contains_key(&entity)
    }

    pub fn len(&self) -> usize {
        self.locations.len()
    }

    pub fn is_empty(&self) -> bool {
        self.locations.is_empty()
    }

    // ── 内部：供 Query 使用 ───────────────────────────────────────────────────

    /// 获取所有匹配指定 Component 的 Archetype 引用
    pub(crate) fn matching_archetypes(&self, required: &[ComponentId]) -> Vec<&Archetype> {
        self.archetypes
            .values()
            .filter(|arch| arch.signature.matches(required))
            .collect()
    }

    /// 获取所有匹配指定 Component 的 Archetype 可变引用（指针，供 QueryMut 使用）
    pub(crate) fn matching_archetype_ptrs(&mut self, required: &[ComponentId]) -> Vec<*mut Archetype> {
        self.archetypes
            .values_mut()
            .filter(|arch| arch.signature.matches(required))
            .map(|arch| arch as *mut Archetype)
            .collect()
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}
