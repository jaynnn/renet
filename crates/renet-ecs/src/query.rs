//! Query 模块 — 直接遍历 Archetype Column（零哈希查找）

use crate::{
    archetype::Archetype,
    component::{Component, ComponentId},
    entity::Entity,
    world::World,
};

// ── QueryParam trait ──────────────────────────────────────────────────────────

pub trait QueryParam: Sized {
    type Item<'w>;
    fn component_ids() -> Vec<ComponentId>;
    /// 单 Entity 访问（用于 World::get）
    fn fetch<'w>(world: &'w World, entity: Entity) -> Option<Self::Item<'w>>;
    /// 从 Archetype 第 row 行获取（零哈希，直接指针）
    /// SAFETY: row 必须在范围内
    unsafe fn fetch_arch<'w>(arch: &'w Archetype, row: usize) -> Option<Self::Item<'w>>;
}

// ── QueryParamMut trait ───────────────────────────────────────────────────────

pub trait QueryParamMut: Sized {
    type Item<'w>;
    fn component_ids() -> Vec<ComponentId>;
    /// SAFETY: 调用方保证不同行之间无别名
    unsafe fn fetch_arch_mut<'w>(arch: *mut Archetype, row: usize) -> Option<Self::Item<'w>>;
}

// ── Query（不可变）────────────────────────────────────────────────────────────

pub struct Query<'w, Q: QueryParam> {
    world: &'w World,
    _marker: std::marker::PhantomData<Q>,
}

impl<'w, Q: QueryParam> Query<'w, Q> {
    pub(crate) fn new(world: &'w World) -> Self {
        Self { world, _marker: std::marker::PhantomData }
    }

    pub fn for_each<F>(&self, mut f: F)
    where
        F: FnMut(Q::Item<'_>),
    {
        let required = Q::component_ids();
        for arch in self.world.matching_archetypes(&required) {
            for row in 0..arch.len() {
                unsafe {
                    if let Some(item) = Q::fetch_arch(arch, row) {
                        f(item);
                    }
                }
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (Entity, Q::Item<'_>)> + '_ {
        let required = Q::component_ids();
        let archetypes = self.world.matching_archetypes(&required);
        archetypes.into_iter().flat_map(|arch| {
            (0..arch.len()).filter_map(move |row| unsafe {
                Q::fetch_arch(arch, row).map(|item| (arch.entities[row], item))
            })
        })
    }

    pub fn count(&self) -> usize {
        let required = Q::component_ids();
        self.world.matching_archetypes(&required).iter().map(|a| a.len()).sum()
    }
}

// ── QueryMut（可变）───────────────────────────────────────────────────────────

pub struct QueryMut<'w, Q: QueryParamMut> {
    arch_ptrs: Vec<*mut Archetype>,
    _marker: std::marker::PhantomData<(&'w mut World, Q)>,
}

impl<'w, Q: QueryParamMut> QueryMut<'w, Q> {
    pub(crate) fn new(world: &'w mut World) -> Self {
        let required = Q::component_ids();
        let arch_ptrs = world.matching_archetype_ptrs(&required);
        Self { arch_ptrs, _marker: std::marker::PhantomData }
    }

    pub fn for_each<F>(&mut self, mut f: F)
    where
        F: FnMut(Q::Item<'_>),
    {
        for &arch_ptr in &self.arch_ptrs {
            let len = unsafe { (*arch_ptr).len() };
            for row in 0..len {
                if let Some(item) = unsafe { Q::fetch_arch_mut(arch_ptr, row) } {
                    f(item);
                }
            }
        }
    }

    pub fn count(&self) -> usize {
        self.arch_ptrs.iter().map(|&p| unsafe { (*p).len() }).sum()
    }
}

// ── Ref<T> ────────────────────────────────────────────────────────────────────

pub struct Ref<T>(std::marker::PhantomData<T>);

impl<T: Component> QueryParam for Ref<T> {
    type Item<'w> = &'w T;
    fn component_ids() -> Vec<ComponentId> { vec![ComponentId::of::<T>()] }
    fn fetch<'w>(world: &'w World, entity: Entity) -> Option<Self::Item<'w>> {
        world.get::<T>(entity)
    }
    unsafe fn fetch_arch<'w>(arch: &'w Archetype, row: usize) -> Option<Self::Item<'w>> {
        arch.get::<T>(row)
    }
}

// ── Ref2<A,B> ─────────────────────────────────────────────────────────────────

pub struct Ref2<A, B>(std::marker::PhantomData<(A, B)>);

impl<A: Component, B: Component> QueryParam for Ref2<A, B> {
    type Item<'w> = (&'w A, &'w B);
    fn component_ids() -> Vec<ComponentId> {
        vec![ComponentId::of::<A>(), ComponentId::of::<B>()]
    }
    fn fetch<'w>(world: &'w World, entity: Entity) -> Option<Self::Item<'w>> {
        Some((world.get::<A>(entity)?, world.get::<B>(entity)?))
    }
    unsafe fn fetch_arch<'w>(arch: &'w Archetype, row: usize) -> Option<Self::Item<'w>> {
        Some((arch.get::<A>(row)?, arch.get::<B>(row)?))
    }
}

// ── Ref3<A,B,C> ───────────────────────────────────────────────────────────────

pub struct Ref3<A, B, C>(std::marker::PhantomData<(A, B, C)>);

impl<A: Component, B: Component, C: Component> QueryParam for Ref3<A, B, C> {
    type Item<'w> = (&'w A, &'w B, &'w C);
    fn component_ids() -> Vec<ComponentId> {
        vec![ComponentId::of::<A>(), ComponentId::of::<B>(), ComponentId::of::<C>()]
    }
    fn fetch<'w>(world: &'w World, entity: Entity) -> Option<Self::Item<'w>> {
        Some((world.get::<A>(entity)?, world.get::<B>(entity)?, world.get::<C>(entity)?))
    }
    unsafe fn fetch_arch<'w>(arch: &'w Archetype, row: usize) -> Option<Self::Item<'w>> {
        Some((arch.get::<A>(row)?, arch.get::<B>(row)?, arch.get::<C>(row)?))
    }
}

// ── Ref4<A,B,C,D> ─────────────────────────────────────────────────────────────

pub struct Ref4<A, B, C, D>(std::marker::PhantomData<(A, B, C, D)>);

impl<A: Component, B: Component, C: Component, D: Component> QueryParam for Ref4<A, B, C, D> {
    type Item<'w> = (&'w A, &'w B, &'w C, &'w D);
    fn component_ids() -> Vec<ComponentId> {
        vec![ComponentId::of::<A>(), ComponentId::of::<B>(), ComponentId::of::<C>(), ComponentId::of::<D>()]
    }
    fn fetch<'w>(world: &'w World, entity: Entity) -> Option<Self::Item<'w>> {
        Some((world.get::<A>(entity)?, world.get::<B>(entity)?, world.get::<C>(entity)?, world.get::<D>(entity)?))
    }
    unsafe fn fetch_arch<'w>(arch: &'w Archetype, row: usize) -> Option<Self::Item<'w>> {
        Some((arch.get::<A>(row)?, arch.get::<B>(row)?, arch.get::<C>(row)?, arch.get::<D>(row)?))
    }
}

// ── Mut<T> ────────────────────────────────────────────────────────────────────

pub struct Mut<T>(std::marker::PhantomData<T>);

impl<T: Component> QueryParamMut for Mut<T> {
    type Item<'w> = &'w mut T;
    fn component_ids() -> Vec<ComponentId> { vec![ComponentId::of::<T>()] }
    unsafe fn fetch_arch_mut<'w>(arch: *mut Archetype, row: usize) -> Option<Self::Item<'w>> {
        (*arch).get_mut::<T>(row)
    }
}

// ── MutRef<A,B> ───────────────────────────────────────────────────────────────

pub struct MutRef<A, B>(std::marker::PhantomData<(A, B)>);

impl<A: Component, B: Component> QueryParamMut for MutRef<A, B> {
    type Item<'w> = (&'w mut A, &'w B);
    fn component_ids() -> Vec<ComponentId> {
        vec![ComponentId::of::<A>(), ComponentId::of::<B>()]
    }
    unsafe fn fetch_arch_mut<'w>(arch: *mut Archetype, row: usize) -> Option<Self::Item<'w>> {
        let a = (*arch).get_mut::<A>(row)?;
        let b = (*arch).get::<B>(row)?;
        Some((a, b))
    }
}

// ── Mut2<A,B> ─────────────────────────────────────────────────────────────────

pub struct Mut2<A, B>(std::marker::PhantomData<(A, B)>);

impl<A: Component, B: Component> QueryParamMut for Mut2<A, B> {
    type Item<'w> = (&'w mut A, &'w mut B);
    fn component_ids() -> Vec<ComponentId> {
        vec![ComponentId::of::<A>(), ComponentId::of::<B>()]
    }
    unsafe fn fetch_arch_mut<'w>(arch: *mut Archetype, row: usize) -> Option<Self::Item<'w>> {
        // SAFETY: A 和 B 是不同类型，Column 不同，无别名
        let arch_ref = &mut *arch;
        let a_ptr = arch_ref.columns.get_mut(&ComponentId::of::<A>())?.get_ptr_mut(row) as *mut A;
        let b_ptr = arch_ref.columns.get_mut(&ComponentId::of::<B>())?.get_ptr_mut(row) as *mut B;
        Some((&mut *a_ptr, &mut *b_ptr))
    }
}
