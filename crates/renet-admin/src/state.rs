//! 应用全局状态

use std::sync::Arc;
use crate::db::Db;

/// 共享应用状态（注入所有 handler）
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Db>,
    pub redis_url: String,
    pub redis_key: String,
}
