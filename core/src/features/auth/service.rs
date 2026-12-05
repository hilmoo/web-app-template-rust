use std::sync::Arc;

use argon2::PasswordVerifier;
use argon2::password_hash::phc::PasswordHash;
use async_trait::async_trait;
use uuid::Uuid;

use super::service_session::{hash_password_argon, hash_session_token, new_session};
use crate::features::auth::errors::AuthError;
use crate::features::auth::repository::Repository;
use crate::features::auth::types::{AuthResult, LoginInput, RegisterInput, UpdateMeInput, User};

#[async_trait]
pub trait Service: Send + Sync {
    async fn login(&self, input: LoginInput) -> Result<AuthResult, AuthError>;
    async fn register(&self, input: RegisterInput) -> Result<AuthResult, AuthError>;
    async fn logout(&self, token: &str) -> Result<(), AuthError>;
    async fn me(&self, user_id: Uuid) -> Result<User, AuthError>;
    async fn update_me(&self, user_id: Uuid, input: UpdateMeInput) -> Result<User, AuthError>;
}

pub struct AuthService {
    repo: Arc<dyn Repository>,
    secret: String,
}

impl AuthService {
    pub fn new(repo: Arc<dyn Repository>, secret: impl Into<String>) -> Self {
        Self {
            repo,
            secret: secret.into(),
        }
    }

    pub(super) fn repo(&self) -> &dyn Repository {
        self.repo.as_ref()
    }

    pub(super) fn secret(&self) -> &str {
        &self.secret
    }
}

#[async_trait]
impl Service for AuthService {
    async fn login(&self, input: LoginInput) -> Result<AuthResult, AuthError> {
        let user = match self.repo.find_user_by_email(&normalize_email(&input.email)).await {
            Err(AuthError::UserNotFound) => return Err(AuthError::InvalidCredentials),
            other => other?,
        };
        let Some(stored) = user.password_hash.as_deref() else {
            return Err(AuthError::InvalidCredentials);
        };

        let hash =
            PasswordHash::new(stored).map_err(|e| AuthError::internal("auth: verify password", anyhow::anyhow!(e)))?;
        if argon2::Argon2::default()
            .verify_password(input.password.as_bytes(), &hash)
            .is_err()
        {
            return Err(AuthError::InvalidCredentials);
        }

        let (token, session) = new_session(&self.secret, input.meta);
        self.repo.create_session(user.id, session).await?;
        Ok(AuthResult { user, token })
    }

    async fn register(&self, input: RegisterInput) -> Result<AuthResult, AuthError> {
        let password_hash = hash_password_argon(&input.password)?;
        let (token, session) = new_session(&self.secret, input.meta);
        let user = self
            .repo
            .create_user_with_session(
                &normalize_email(&input.email),
                &input.full_name,
                &password_hash,
                session,
            )
            .await?;
        Ok(AuthResult { user, token })
    }

    async fn logout(&self, token: &str) -> Result<(), AuthError> {
        self.repo
            .delete_session_by_token_hash(&hash_session_token(&self.secret, token))
            .await
    }

    async fn me(&self, user_id: Uuid) -> Result<User, AuthError> {
        self.repo.find_user_by_id(user_id).await
    }

    async fn update_me(&self, user_id: Uuid, input: UpdateMeInput) -> Result<User, AuthError> {
        let input = UpdateMeInput {
            email: input.email.as_deref().map(normalize_email),
            ..input
        };
        self.repo.update_user(user_id, input).await
    }
}

fn normalize_email(email: &str) -> String {
    email.to_lowercase()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;
    use crate::features::auth::errors::AuthError;
    use crate::features::auth::repository::Repository;
    use crate::features::auth::types::{LoginInput, NewSession, RegisterInput, SessionMeta, UpdateMeInput, User};
    use crate::helper::SessionResolver;

    #[derive(Default)]
    struct FakeRepo {
        users: Mutex<HashMap<String, User>>,
        sessions: Mutex<HashMap<String, Uuid>>,
    }

    impl FakeRepo {
        fn insert_user(&self, user: User) {
            self.users.lock().unwrap().insert(user.email.clone(), user);
        }
    }

    #[async_trait]
    impl Repository for FakeRepo {
        async fn find_user_by_id(&self, id: Uuid) -> Result<User, AuthError> {
            let users = self.users.lock().unwrap();
            users
                .values()
                .find(|u| u.id == id)
                .cloned()
                .ok_or(AuthError::UserNotFound)
        }

        async fn find_user_by_email(&self, email: &str) -> Result<User, AuthError> {
            self.users
                .lock()
                .unwrap()
                .get(email)
                .cloned()
                .ok_or(AuthError::UserNotFound)
        }

        async fn update_user(&self, id: Uuid, input: UpdateMeInput) -> Result<User, AuthError> {
            let mut user = self.find_user_by_id(id).await?;
            if let Some(email) = input.email {
                self.users.lock().unwrap().remove(&user.email);
                user.email = email;
            }
            if let Some(full_name) = input.full_name {
                user.full_name = full_name;
            }
            self.insert_user(user.clone());
            Ok(user)
        }

        async fn create_user_with_session(
            &self,
            email: &str,
            full_name: &str,
            password_hash: &str,
            session: NewSession,
        ) -> Result<User, AuthError> {
            if self.users.lock().unwrap().contains_key(email) {
                return Err(AuthError::EmailAlreadyRegistered);
            }
            let user = User {
                id: Uuid::new_v4(),
                email: email.to_string(),
                full_name: full_name.to_string(),
                password_hash: Some(password_hash.to_string()),
                created_at: Utc::now(),
            };
            self.insert_user(user.clone());
            self.create_session(user.id, session).await?;
            Ok(user)
        }

        async fn create_session(&self, user_id: Uuid, session: NewSession) -> Result<(), AuthError> {
            self.sessions.lock().unwrap().insert(session.token_hash, user_id);
            Ok(())
        }

        async fn find_session_user_id(&self, token_hash: &str) -> Result<Uuid, AuthError> {
            self.sessions
                .lock()
                .unwrap()
                .get(token_hash)
                .copied()
                .ok_or(AuthError::SessionNotFound)
        }

        async fn delete_session_by_token_hash(&self, token_hash: &str) -> Result<(), AuthError> {
            self.sessions.lock().unwrap().remove(token_hash);
            Ok(())
        }
    }

    fn register_in(email: &str, password: &str) -> RegisterInput {
        RegisterInput {
            email: email.to_string(),
            full_name: "A".to_string(),
            password: password.to_string(),
            meta: SessionMeta::default(),
        }
    }

    fn login_in(email: &str, password: &str) -> LoginInput {
        LoginInput {
            email: email.to_string(),
            password: password.to_string(),
            meta: SessionMeta::default(),
        }
    }

    #[tokio::test]
    async fn register_login_logout() {
        let svc = AuthService::new(Arc::new(FakeRepo::default()), "secret");

        let reg = svc.register(register_in("a@example.com", "pw")).await.unwrap();
        assert_eq!(svc.user_id_by_token(&reg.token).await.unwrap(), reg.user.id);

        let dup = svc.register(register_in("a@example.com", "pw")).await.unwrap_err();
        assert!(matches!(dup, AuthError::EmailAlreadyRegistered), "{dup:?}");

        let login = svc.login(login_in("a@example.com", "pw")).await.unwrap();
        assert_eq!(login.user.id, reg.user.id);

        svc.logout(&login.token).await.unwrap();
        let after = svc.user_id_by_token(&login.token).await.unwrap_err();
        assert!(
            matches!(after.downcast_ref::<AuthError>(), Some(AuthError::SessionNotFound)),
            "{after:?}"
        );
    }

    #[tokio::test]
    async fn login_rejects_bad_credentials() {
        let repo = Arc::new(FakeRepo::default());
        let svc = AuthService::new(repo.clone(), "secret");
        svc.register(register_in("a@example.com", "pw")).await.unwrap();
        repo.insert_user(User {
            id: Uuid::new_v4(),
            email: "nopw@example.com".to_string(),
            full_name: String::new(),
            password_hash: None,
            created_at: Utc::now(),
        });

        for (name, input) in [
            ("unknown email", login_in("missing@example.com", "pw")),
            ("wrong password", login_in("a@example.com", "nope")),
            ("no password set", login_in("nopw@example.com", "pw")),
        ] {
            let err = svc.login(input).await.unwrap_err();
            assert!(matches!(err, AuthError::InvalidCredentials), "{name}: {err:?}");
        }
    }

    #[tokio::test]
    async fn email_is_case_insensitive() {
        let svc = AuthService::new(Arc::new(FakeRepo::default()), "secret");
        let reg = svc.register(register_in("MiXed@Example.com", "pw")).await.unwrap();
        assert_eq!(reg.user.email, "mixed@example.com");

        let dup = svc.register(register_in("mixed@EXAMPLE.com", "pw")).await.unwrap_err();
        assert!(matches!(dup, AuthError::EmailAlreadyRegistered), "{dup:?}");

        let login = svc.login(login_in("MIXED@example.com", "pw")).await.unwrap();
        assert_eq!(login.user.id, reg.user.id);

        let updated = svc
            .update_me(
                reg.user.id,
                UpdateMeInput {
                    email: Some("New@Example.com".into()),
                    full_name: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.email, "new@example.com");
    }
}
