use argon2::{Algorithm, Argon2, Params, PasswordHasher, Version};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE;
use chrono::{Duration, Utc};
use hmac::{Hmac, KeyInit, Mac};
use rand::RngExt;
use sha2::Sha256;
use uuid::Uuid;

use super::errors::AuthError;
use super::service::AuthService;
use super::types::{NewSession, SessionMeta};
use crate::helper::SessionResolver;

pub const SESSION_DURATION: Duration = Duration::days(7);
const RANDOM_TOKEN_BYTES: usize = 32;
const ARGON_MEMORY_KIB: u32 = 65536;
const ARGON_ITERATIONS: u32 = 3;
const ARGON_PARALLELISM: u32 = 4;
const ARGON_HASH_BYTES: usize = 32;
const ARGON_SALT_BYTES: usize = 16;

#[expect(clippy::expect_used, reason = "HMAC accepts keys of any length")]
pub fn hash_session_token(secret: &str, token: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(token.as_bytes());
    URL_SAFE.encode(mac.finalize().into_bytes())
}

pub fn new_session_token() -> String {
    let mut bytes = [0u8; RANDOM_TOKEN_BYTES];
    rand::rng().fill(&mut bytes);
    URL_SAFE.encode(bytes)
}

pub fn new_session(secret: &str, meta: SessionMeta) -> (String, NewSession) {
    let token = new_session_token();
    let session = NewSession {
        token_hash: hash_session_token(secret, &token),
        expires_at: Utc::now() + SESSION_DURATION,
        meta,
    };
    (token, session)
}

pub fn hash_password_argon(plain: &str) -> Result<String, AuthError> {
    let internal = |e: &dyn std::fmt::Display| AuthError::internal("auth: hash password", anyhow::anyhow!("{e}"));
    let params = Params::new(
        ARGON_MEMORY_KIB,
        ARGON_ITERATIONS,
        ARGON_PARALLELISM,
        Some(ARGON_HASH_BYTES),
    )
    .map_err(|e| internal(&e))?;
    let mut salt = [0u8; ARGON_SALT_BYTES];
    rand::rng().fill(&mut salt);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_with_salt(plain.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| internal(&e))
}

#[async_trait]
impl SessionResolver for AuthService {
    async fn user_id_by_token(&self, token: &str) -> anyhow::Result<Uuid> {
        Ok(self
            .repo()
            .find_session_user_id(&hash_session_token(self.secret(), token))
            .await?)
    }
}
