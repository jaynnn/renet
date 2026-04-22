//! 认证 handler：登录、登出、注册申请

use axum::{
    extract::State,
    response::{IntoResponse, Redirect},
    Form,
};
use serde::Deserialize;
use tower_sessions::Session;

use crate::state::AppState;
use crate::templates::{ApplyPage, LoginPage};

pub const SESSION_USER_KEY: &str = "username";

// ── 登录 ──────────────────────────────────────────────────────────────────────

pub async fn get_login(session: Session) -> impl IntoResponse {
    if session.get::<String>(SESSION_USER_KEY).await.ok().flatten().is_some() {
        return Redirect::to("/").into_response();
    }
    LoginPage { error: None }.into_response()
}

#[derive(Deserialize)]
pub struct LoginForm {
    pub username: String,
    pub password: String,
}

pub async fn post_login(
    session: Session,
    State(state): State<AppState>,
    Form(form): Form<LoginForm>,
) -> impl IntoResponse {
    match state.db.verify_password(&form.username, &form.password) {
        Ok(true) => {
            session
                .insert(SESSION_USER_KEY, form.username)
                .await
                .ok();
            Redirect::to("/").into_response()
        }
        _ => LoginPage {
            error: Some("用户名或密码错误".into()),
        }
        .into_response(),
    }
}

pub async fn post_logout(session: Session) -> impl IntoResponse {
    session.flush().await.ok();
    Redirect::to("/login")
}

// ── 注册申请 ──────────────────────────────────────────────────────────────────

pub async fn get_apply(session: Session) -> impl IntoResponse {
    if session.get::<String>(SESSION_USER_KEY).await.ok().flatten().is_some() {
        return Redirect::to("/").into_response();
    }
    ApplyPage { error: None, success: false }.into_response()
}

#[derive(Deserialize)]
pub struct ApplyForm {
    pub username: String,
    pub password: String,
    pub reason: String,
}

pub async fn post_apply(
    State(state): State<AppState>,
    Form(form): Form<ApplyForm>,
) -> impl IntoResponse {
    match state
        .db
        .create_application(&form.username, &form.password, &form.reason)
    {
        Ok(_) => ApplyPage { error: None, success: true }.into_response(),
        Err(e) => ApplyPage {
            error: Some(e.to_string()),
            success: false,
        }
        .into_response(),
    }
}
