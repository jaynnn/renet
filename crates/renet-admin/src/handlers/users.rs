//! 用户管理 handler（管理员专用）

use axum::{
    extract::{Form, Path, State},
    response::{IntoResponse, Redirect},
};
use serde::Deserialize;
use tower_sessions::Session;

use crate::db::Role;
use crate::handlers::auth::SESSION_USER_KEY;
use crate::state::AppState;
use crate::templates::{ApplicationsPage, UsersPage};

// ── 首页跳转 ──────────────────────────────────────────────────────────────────

pub async fn get_index(session: Session) -> impl IntoResponse {
    if session.get::<String>(SESSION_USER_KEY).await.ok().flatten().is_some() {
        Redirect::to("/cluster")
    } else {
        Redirect::to("/login")
    }
}

// ── 用户列表 ──────────────────────────────────────────────────────────────────

pub async fn get_users(
    session: Session,
    State(state): State<AppState>,
) -> impl IntoResponse {
    let Some(username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };

    let users = state.db.list_users().unwrap_or_default();
    UsersPage {
        username,
        users,
        error: None,
        success: None,
    }
    .into_response()
}

#[derive(Deserialize)]
pub struct ChangeRoleForm {
    pub role: String,
}

pub async fn post_change_role(
    session: Session,
    State(state): State<AppState>,
    Path(target): Path<String>,
    Form(form): Form<ChangeRoleForm>,
) -> impl IntoResponse {
    let Some(username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };

    // 不能修改自己的角色
    if target == username {
        let users = state.db.list_users().unwrap_or_default();
        return UsersPage {
            username,
            users,
            error: Some("不能修改自己的角色".into()),
            success: None,
        }
        .into_response();
    }

    let role = if form.role == "admin" { Role::Admin } else { Role::Member };
    if let Err(e) = state.db.update_role(&target, role) {
        let users = state.db.list_users().unwrap_or_default();
        return UsersPage {
            username,
            users,
            error: Some(e.to_string()),
            success: None,
        }
        .into_response();
    }

    Redirect::to("/users").into_response()
}

pub async fn post_delete_user(
    session: Session,
    State(state): State<AppState>,
    Path(target): Path<String>,
) -> impl IntoResponse {
    let Some(username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };

    if target == username {
        let users = state.db.list_users().unwrap_or_default();
        return UsersPage {
            username,
            users,
            error: Some("不能删除自己".into()),
            success: None,
        }
        .into_response();
    }

    state.db.delete_user(&target).ok();
    Redirect::to("/users").into_response()
}

// ── 注册申请审批 ──────────────────────────────────────────────────────────────

pub async fn get_applications(
    session: Session,
    State(state): State<AppState>,
) -> impl IntoResponse {
    let Some(username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };

    let applications = state.db.list_applications().unwrap_or_default();
    ApplicationsPage {
        username,
        applications,
        error: None,
    }
    .into_response()
}

#[derive(Deserialize)]
pub struct ReviewForm {
    pub action: String, // "approve" | "reject"
}

pub async fn post_review_application(
    session: Session,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Form(form): Form<ReviewForm>,
) -> impl IntoResponse {
    let Some(username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };

    let approve = form.action == "approve";
    if let Err(e) = state.db.review_application(&id, approve, &username) {
        let applications = state.db.list_applications().unwrap_or_default();
        return ApplicationsPage {
            username,
            applications,
            error: Some(e.to_string()),
        }
        .into_response();
    }

    Redirect::to("/applications").into_response()
}

// ── 辅助 ─────────────────────────────────────────────────────────────────────

async fn require_admin(session: &Session, state: &AppState) -> Option<String> {
    let username = session.get::<String>(SESSION_USER_KEY).await.ok()??;
    let user = state.db.get_user(&username).ok()??;
    if user.role != Role::Admin {
        return None;
    }
    Some(username)
}
