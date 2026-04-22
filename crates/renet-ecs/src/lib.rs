//! # renet-ecs
//!
//! 高性能 ECS（Entity Component System）实现，基于 Archetype SoA 连续内存布局。

pub mod entity;
pub mod component;
pub mod archetype;
pub mod world;
pub mod query;
pub mod system;

pub use entity::{Entity, EntityBuilder};
pub use component::Component;
pub use world::World;
pub use query::{
    Query, QueryMut, QueryParam, QueryParamMut,
    Ref, Ref2, Ref3, Ref4,
    Mut, Mut2, MutRef,
};
pub use system::{System, SystemStage};

#[derive(Debug, thiserror::Error)]
pub enum EcsError {
    #[error("Entity {0:?} not found")]
    EntityNotFound(Entity),
    #[error("Component not found")]
    ComponentNotFound,
    #[error("Invalid operation: {0}")]
    InvalidOperation(String),
}

pub type EcsResult<T> = Result<T, EcsError>;

pub mod prelude {
    pub use crate::{
        Component, Entity, EntityBuilder, World, Query, System, SystemStage,
        EcsError, EcsResult,
    };
}
