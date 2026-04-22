//! 嵌入式数据库（sled）封装：用户、权限、注册申请

use anyhow::{bail, Context, Result};
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// 用户角色
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// 超级管理员（初始用户 jaynlo）
    Admin,
    /// 普通成员（审批通过后）
    Member,
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Role::Admin => write!(f, "admin"),
            Role::Member => write!(f, "member"),
        }
    }
}

/// 用户记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub username: String,
    pub password_hash: String,
    pub role: Role,
    pub created_at: DateTime<Utc>,
}

/// 注册申请状态
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ApplyStatus {
    Pending,
    Approved,
    Rejected,
}

impl std::fmt::Display for ApplyStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApplyStatus::Pending => write!(f, "待审批"),
            ApplyStatus::Approved => write!(f, "已通过"),
            ApplyStatus::Rejected => write!(f, "已拒绝"),
        }
    }
}

/// 注册申请记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Application {
    pub id: String,
    pub username: String,
    pub password_hash: String,
    pub reason: String,
    pub status: ApplyStatus,
    pub created_at: DateTime<Utc>,
    pub reviewed_at: Option<DateTime<Utc>>,
    pub reviewer: Option<String>,
}

/// 数据库句柄
#[derive(Clone)]
pub struct Db {
    users: sled::Tree,
    apps: sled::Tree,
}

impl Db {
    /// 打开或创建数据库，并初始化默认管理员账号
    pub fn open(path: &str) -> Result<Self> {
        let db = sled::open(path).with_context(|| format!("打开数据库失败: {}", path))?;
        let users = db.open_tree("users")?;
        let apps = db.open_tree("applications")?;

        let s = Self { users, apps };

        // 初始化默认管理员
        if s.get_user("jaynlo")?.is_none() {
            s.create_user("jaynlo", "Jn_jayn4843", Role::Admin)?;
            tracing::info!("已初始化默认管理员账号 jaynlo");
        }

        Ok(s)
    }

    // ── 用户操作 ──────────────────────────────────────────────────────────────

    pub fn create_user(&self, username: &str, password: &str, role: Role) -> Result<()> {
        if self.get_user(username)?.is_some() {
            bail!("用户名 `{}` 已存在", username);
        }
        let hash = hash_password(password)?;
        let user = User {
            username: username.to_string(),
            password_hash: hash,
            role,
            created_at: Utc::now(),
        };
        self.save_user(&user)
    }

    pub fn get_user(&self, username: &str) -> Result<Option<User>> {
        match self.users.get(username.as_bytes())? {
            Some(v) => Ok(Some(serde_json::from_slice(&v)?)),
            None => Ok(None),
        }
    }

    pub fn list_users(&self) -> Result<Vec<User>> {
        let mut users = Vec::new();
        for item in self.users.iter() {
            let (_, v) = item?;
            users.push(serde_json::from_slice::<User>(&v)?);
        }
        users.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(users)
    }

    pub fn verify_password(&self, username: &str, password: &str) -> Result<bool> {
        match self.get_user(username)? {
            Some(u) => Ok(verify_password(password, &u.password_hash)),
            None => Ok(false),
        }
    }

    pub fn update_password(&self, username: &str, new_password: &str) -> Result<()> {
        let mut user = self
            .get_user(username)?
            .with_context(|| format!("用户不存在: {}", username))?;
        user.password_hash = hash_password(new_password)?;
        self.save_user(&user)
    }

    pub fn update_role(&self, username: &str, role: Role) -> Result<()> {
        let mut user = self
            .get_user(username)?
            .with_context(|| format!("用户不存在: {}", username))?;
        user.role = role;
        self.save_user(&user)
    }

    pub fn delete_user(&self, username: &str) -> Result<()> {
        self.users.remove(username.as_bytes())?;
        Ok(())
    }

    fn save_user(&self, user: &User) -> Result<()> {
        let val = serde_json::to_vec(user)?;
        self.users.insert(user.username.as_bytes(), val)?;
        Ok(())
    }

    // ── 注册申请 ──────────────────────────────────────────────────────────────

    pub fn create_application(
        &self,
        username: &str,
        password: &str,
        reason: &str,
    ) -> Result<String> {
        // 用户名不能与现有用户重复
        if self.get_user(username)?.is_some() {
            bail!("用户名 `{}` 已存在", username);
        }
        // 不能重复申请
        if self
            .list_applications()?
            .iter()
            .any(|a| a.username == username && a.status == ApplyStatus::Pending)
        {
            bail!("已有待审批的申请，请等待审核");
        }

        let id = uuid::Uuid::new_v4().to_string();
        let app = Application {
            id: id.clone(),
            username: username.to_string(),
            password_hash: hash_password(password)?,
            reason: reason.to_string(),
            status: ApplyStatus::Pending,
            created_at: Utc::now(),
            reviewed_at: None,
            reviewer: None,
        };
        let val = serde_json::to_vec(&app)?;
        self.apps.insert(id.as_bytes(), val)?;
        Ok(id)
    }

    pub fn list_applications(&self) -> Result<Vec<Application>> {
        let mut apps = Vec::new();
        for item in self.apps.iter() {
            let (_, v) = item?;
            apps.push(serde_json::from_slice::<Application>(&v)?);
        }
        apps.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(apps)
    }

    pub fn review_application(
        &self,
        id: &str,
        approve: bool,
        reviewer: &str,
    ) -> Result<()> {
        let raw = self
            .apps
            .get(id.as_bytes())?
            .with_context(|| format!("申请不存在: {}", id))?;
        let mut app: Application = serde_json::from_slice(&raw)?;
        if app.status != ApplyStatus::Pending {
            bail!("该申请已处理");
        }

        app.status = if approve {
            ApplyStatus::Approved
        } else {
            ApplyStatus::Rejected
        };
        app.reviewed_at = Some(Utc::now());
        app.reviewer = Some(reviewer.to_string());

        if approve {
            // 直接从申请记录的 hash 创建用户
            let user = User {
                username: app.username.clone(),
                password_hash: app.password_hash.clone(),
                role: Role::Member,
                created_at: Utc::now(),
            };
            self.save_user(&user)?;
        }

        let val = serde_json::to_vec(&app)?;
        self.apps.insert(id.as_bytes(), val)?;
        Ok(())
    }
}

// ── 密码工具 ──────────────────────────────────────────────────────────────────

fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("密码哈希失败: {}", e))?;
    Ok(hash.to_string())
}

fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}
