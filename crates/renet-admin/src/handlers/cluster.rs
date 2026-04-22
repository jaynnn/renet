//! 集群节点监控 handler

use axum::{
    extract::{Form, Path, State},
    response::{IntoResponse, Redirect},
};
use serde::Deserialize;
use tower_sessions::Session;

use crate::cluster::ClusterSnapshot;
use crate::handlers::auth::SESSION_USER_KEY;
use crate::state::AppState;
use crate::templates::{ClusterPage, EditNodePage};

pub async fn get_cluster(
    session: Session,
    State(state): State<AppState>,
) -> impl IntoResponse {
    let Some(username) = session.get::<String>(SESSION_USER_KEY).await.ok().flatten() else {
        return Redirect::to("/login").into_response();
    };

    let snapshot = ClusterSnapshot::fetch(&state.redis_url, &state.redis_key)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!("获取集群快照失败: {}", e);
            ClusterSnapshot {
                nodes: vec![],
                fetched_at: chrono::Utc::now(),
                redis_key: state.redis_key.clone(),
            }
        });

    let user = state.db.get_user(&username).ok().flatten();
    let is_admin = user.map(|u| u.role == crate::db::Role::Admin).unwrap_or(false);

    ClusterPage {
        username,
        is_admin,
        snapshot,
        error: None,
    }
    .into_response()
}

// ── 节点配置编辑（管理员） ────────────────────────────────────────────────────

pub async fn get_edit_node(
    session: Session,
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    let Some(username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };
    // 预填当前地址（从 Redis 读取）
    let current_addr = ClusterSnapshot::get_node_addr(&state.redis_url, &state.redis_key, &name)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    EditNodePage {
        username,
        node_name: name.clone(),
        old_name: name,
        current_addr,
        error: None,
        success: false,
    }
    .into_response()
}

#[derive(Deserialize)]
pub struct EditNodeForm {
    pub name: String,  // 新节点名（可与旧名相同）
    pub addr: String,
}

pub async fn post_edit_node(
    session: Session,
    State(state): State<AppState>,
    Path(old_name): Path<String>,
    Form(form): Form<EditNodeForm>,
) -> impl IntoResponse {
    let Some(username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };

    let new_name = form.name.trim().to_string();
    if new_name.is_empty() {
        return EditNodePage {
            username,
            node_name: new_name,
            old_name: old_name.clone(),
            current_addr: form.addr,
            error: Some("节点名不能为空".into()),
            success: false,
        }
        .into_response();
    }

    let result = if new_name != old_name {
        // 重命名：删旧条目 + 写新条目
        ClusterSnapshot::rename_node(
            &state.redis_url,
            &state.redis_key,
            &old_name,
            &new_name,
            &form.addr,
        )
        .await
    } else {
        // 仅更新地址
        ClusterSnapshot::set_node_addr(&state.redis_url, &state.redis_key, &new_name, &form.addr)
            .await
    };

    match result {
        Ok(_) => {
            tracing::info!(
                "管理员 {} 更新节点 {} → {} 地址为 {}",
                username,
                old_name,
                new_name,
                form.addr
            );
            Redirect::to("/cluster").into_response()
        }
        Err(e) => EditNodePage {
            username,
            node_name: new_name,
            old_name,
            current_addr: form.addr,
            error: Some(e.to_string()),
            success: false,
        }
        .into_response(),
    }
}

pub async fn post_remove_node(
    session: Session,
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    let Some(username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };
    if let Err(e) =
        ClusterSnapshot::remove_node(&state.redis_url, &state.redis_key, &name).await
    {
        tracing::warn!("删除节点 {} 失败: {}", name, e);
    } else {
        tracing::info!("管理员 {} 删除节点 {}", username, name);
    }
    Redirect::to("/cluster").into_response()
}

// ── 指标采集开关 ─────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct MetricsToggleForm {
    pub enabled: Option<String>, // "1" = 开启，缺省/其他 = 关闭
}

/// 向节点的实时指标 HTTP 端点发送 enable/disable 指令
async fn call_node_metrics_toggle(
    redis_url: &str,
    redis_key: &str,
    name: &str,
    enabled: bool,
) -> Result<(), String> {
    let addr = ClusterSnapshot::get_node_addr(redis_url, redis_key, name)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("节点 {} 不存在", name))?;

    let port = ClusterSnapshot::get_metrics_port(redis_url, redis_key, name)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("节点 {} 未配置 metrics_http_port", name))?;

    let host = addr.split(':').next().unwrap_or(addr.as_str());
    let endpoint = if enabled { "enable" } else { "disable" };
    let url = format!("http://{}:{}/metrics/{}", host, port, endpoint);

    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?
        .post(&url)
        .send()
        .await
        .map_err(|e| format!("连接节点失败: {}", e))?;

    Ok(())
}

pub async fn post_toggle_node_metrics(
    session: Session,
    State(state): State<AppState>,
    Path(name): Path<String>,
    Form(form): Form<MetricsToggleForm>,
) -> impl IntoResponse {
    let Some(_username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };
    let enabled = form.enabled.as_deref() == Some("1");
    if let Err(e) = call_node_metrics_toggle(
        &state.redis_url, &state.redis_key, &name, enabled,
    ).await {
        tracing::warn!("设置节点 {} 指标开关失败: {}", name, e);
    }
    Redirect::to("/cluster").into_response()
}

pub async fn post_toggle_global_metrics(
    session: Session,
    State(state): State<AppState>,
    Form(form): Form<MetricsToggleForm>,
) -> impl IntoResponse {
    let Some(_username) = require_admin(&session, &state).await else {
        return Redirect::to("/login").into_response();
    };
    let enabled = form.enabled.as_deref() == Some("1");

    // 读取所有节点，逐个发送指令
    let snapshot = ClusterSnapshot::fetch(&state.redis_url, &state.redis_key).await;
    if let Ok(snap) = snapshot {
        for node in &snap.nodes {
            if node.metrics_port.is_some() {
                if let Err(e) = call_node_metrics_toggle(
                    &state.redis_url, &state.redis_key, &node.name, enabled,
                ).await {
                    tracing::warn!("全局切换：节点 {} 指标开关失败: {}", node.name, e);
                }
            }
        }
    }
    Redirect::to("/cluster").into_response()
}

// ── 实时指标拉取（代理到节点 HTTP 端点） ─────────────────────────────────────

/// 代理请求到节点的 `GET /metrics` 端点，返回实时 Actor 快照（JSON）。
pub async fn get_node_live_metrics(
    session: Session,
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    use axum::http::StatusCode;
    use axum::Json;
    use serde_json::json;

    let Some(_) = session.get::<String>(SESSION_USER_KEY).await.ok().flatten() else {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "未登录"}))).into_response();
    };

    proxy_node_http(&state, &name, "GET", "/metrics").await
}

/// 代理 enable/disable 指令到节点 HTTP 端点（AJAX 调用）。
pub async fn post_node_metrics_action(
    session: Session,
    State(state): State<AppState>,
    Path((name, action)): Path<(String, String)>,
) -> impl IntoResponse {
    use axum::http::StatusCode;
    use axum::Json;
    use serde_json::json;

    // 需要登录（只读操作不需要管理员，但 enable/disable 需要）
    let Some(username) = session.get::<String>(SESSION_USER_KEY).await.ok().flatten() else {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "未登录"}))).into_response();
    };

    let user = state.db.get_user(&username).ok().flatten();
    let is_admin = user.map(|u| u.role == crate::db::Role::Admin).unwrap_or(false);
    if !is_admin {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "需要管理员权限"}))).into_response();
    }

    if action != "enable" && action != "disable" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "无效操作"}))).into_response();
    }

    proxy_node_http(&state, &name, "POST", &format!("/metrics/{}", action)).await
}

/// 通用节点 HTTP 代理：读取节点 addr + metrics_port，转发请求并原样返回响应。
async fn proxy_node_http(
    state: &AppState,
    name: &str,
    method: &str,
    path: &str,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::Json;
    use serde_json::json;

    let addr = match ClusterSnapshot::get_node_addr(&state.redis_url, &state.redis_key, name).await {
        Ok(Some(a)) => a,
        Ok(None) => return (StatusCode::NOT_FOUND, Json(json!({"error": "节点不存在"}))).into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response(),
    };

    let port = match ClusterSnapshot::get_metrics_port(&state.redis_url, &state.redis_key, name).await {
        Ok(Some(p)) => p,
        Ok(None) => return (StatusCode::NOT_FOUND, Json(json!({"error": "该节点未配置 metrics_http_port"}))).into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response(),
    };

    let host = addr.split(':').next().unwrap_or(addr.as_str());
    let url = format!("http://{}:{}{}", host, port, path);

    tracing::debug!("代理节点请求 {} {}", method, url);

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
    {
        Ok(c) => c,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": format!("构建客户端失败: {}", e)}))).into_response(),
    };

    let req = if method == "POST" { client.post(&url) } else { client.get(&url) };

    match req.send().await {
        Ok(resp) => match resp.bytes().await {
            Ok(body) => (StatusCode::OK, [("content-type", "application/json")], body).into_response(),
            Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({"error": format!("读取响应失败: {}", e)}))).into_response(),
        },
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": format!("连接节点失败: {}", e)}))).into_response(),
    }
}

// ── 辅助 ─────────────────────────────────────────────────────────────────────

async fn require_admin(session: &Session, state: &AppState) -> Option<String> {
    let username = session.get::<String>(SESSION_USER_KEY).await.ok()??;
    let user = state.db.get_user(&username).ok()??;
    if user.role != crate::db::Role::Admin {
        return None;
    }
    Some(username)
}
