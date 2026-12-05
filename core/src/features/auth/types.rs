use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub full_name: String,
    pub password_hash: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct SessionMeta {
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LoginInput {
    pub email: String,
    pub password: String,
    pub meta: SessionMeta,
}

#[derive(Debug, Clone)]
pub struct RegisterInput {
    pub email: String,
    pub full_name: String,
    pub password: String,
    pub meta: SessionMeta,
}

/// A partial update of the caller; `None` fields are left unchanged.
#[derive(Debug, Clone, Default)]
pub struct UpdateMeInput {
    pub email: Option<String>,
    pub full_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AuthResult {
    pub user: User,
    pub token: String,
}

#[derive(Debug, Clone)]
pub struct NewSession {
    pub token_hash: String,
    pub expires_at: DateTime<Utc>,
    pub meta: SessionMeta,
}
