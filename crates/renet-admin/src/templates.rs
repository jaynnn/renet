//! Askama 模板结构体定义
//!
//! 每个页面手动实现 `axum::response::IntoResponse`，
//! 返回 `Html<String>`，避免 `askama_axum` 带来的 axum-core 版本冲突。

use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

use crate::cluster::ClusterSnapshot;
use crate::db::{Application, User};

/// 辅助宏：将 askama 模板渲染为 axum Response
macro_rules! impl_into_response {
    ($t:ty) => {
        impl IntoResponse for $t {
            fn into_response(self) -> Response {
                match self.render() {
                    Ok(html) => Html(html).into_response(),
                    Err(e) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("模板渲染失败: {}", e),
                    )
                        .into_response(),
                }
            }
        }
    };
}

#[derive(Template)]
#[template(path = "login.html")]
pub struct LoginPage {
    pub error: Option<String>,
}
impl_into_response!(LoginPage);

#[derive(Template)]
#[template(path = "apply.html")]
pub struct ApplyPage {
    pub error: Option<String>,
    pub success: bool,
}
impl_into_response!(ApplyPage);

#[derive(Template)]
#[template(path = "cluster.html")]
pub struct ClusterPage {
    pub username: String,
    pub is_admin: bool,
    pub snapshot: ClusterSnapshot,
    pub error: Option<String>,
}
impl_into_response!(ClusterPage);

#[derive(Template)]
#[template(path = "edit_node.html")]
pub struct EditNodePage {
    pub username: String,
    /// URL 路径中的旧节点名（用于 form action URL）
    pub old_name: String,
    /// 表单中显示/编辑的节点名（新名，初始等于 old_name）
    pub node_name: String,
    pub current_addr: String,
    pub error: Option<String>,
    pub success: bool,
}
impl_into_response!(EditNodePage);

#[derive(Template)]
#[template(path = "users.html")]
pub struct UsersPage {
    pub username: String,
    pub users: Vec<User>,
    pub error: Option<String>,
    pub success: Option<String>,
}
impl_into_response!(UsersPage);

#[derive(Template)]
#[template(path = "applications.html")]
pub struct ApplicationsPage {
    pub username: String,
    pub applications: Vec<Application>,
    pub error: Option<String>,
}
impl_into_response!(ApplicationsPage);
