use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::features::auth::errors::AuthError;
use crate::features::auth::types::{NewSession, UpdateMeInput, User};
use crate::helper::{map_db_error, with_tx};

#[async_trait]
pub trait Repository: Send + Sync {
    async fn find_user_by_id(&self, id: Uuid) -> Result<User, AuthError>;
    async fn find_user_by_email(&self, email: &str) -> Result<User, AuthError>;
    async fn update_user(&self, id: Uuid, input: UpdateMeInput) -> Result<User, AuthError>;
    async fn create_user_with_session(
        &self,
        email: &str,
        full_name: &str,
        password_hash: &str,
        session: NewSession,
    ) -> Result<User, AuthError>;
    async fn create_session(&self, user_id: Uuid, session: NewSession) -> Result<(), AuthError>;
    async fn find_session_user_id(&self, token_hash: &str) -> Result<Uuid, AuthError>;
    async fn delete_session_by_token_hash(&self, token_hash: &str) -> Result<(), AuthError>;
}

pub struct PostgresRepository {
    pool: PgPool,
}

impl PostgresRepository {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

struct UserRow {
    id: Uuid,
    email: String,
    password_hash: Option<String>,
    full_name: String,
    created_at: DateTime<Utc>,
}

impl From<UserRow> for User {
    fn from(r: UserRow) -> Self {
        Self {
            id: r.id,
            email: r.email,
            full_name: r.full_name,
            password_hash: r.password_hash,
            created_at: r.created_at,
        }
    }
}

#[async_trait]
impl Repository for PostgresRepository {
    async fn find_user_by_id(&self, id: Uuid) -> Result<User, AuthError> {
        sqlx::query_as!(
            UserRow,
            r#"SELECT "id", "email", "password_hash", "full_name", "created_at" FROM users WHERE "id" = $1"#,
            id
        )
        .fetch_one(&self.pool)
        .await
        .map(User::from)
        .map_err(|e| map_db_error(e, "auth: find user", Some(AuthError::UserNotFound), None))
    }

    async fn find_user_by_email(&self, email: &str) -> Result<User, AuthError> {
        sqlx::query_as!(
            UserRow,
            r#"SELECT "id", "email", "password_hash", "full_name", "created_at" FROM users WHERE "email" = $1"#,
            email
        )
        .fetch_one(&self.pool)
        .await
        .map(User::from)
        .map_err(|e| map_db_error(e, "auth: find user by email", Some(AuthError::UserNotFound), None))
    }

    async fn update_user(&self, id: Uuid, input: UpdateMeInput) -> Result<User, AuthError> {
        sqlx::query_as!(
            UserRow,
            r#"UPDATE users
               SET "email" = COALESCE($2, "email"),
                   "full_name" = COALESCE($3, "full_name")
               WHERE "id" = $1
               RETURNING "id", "email", "password_hash", "full_name", "created_at""#,
            id,
            input.email,
            input.full_name
        )
        .fetch_one(&self.pool)
        .await
        .map(User::from)
        .map_err(|e| {
            map_db_error(
                e,
                "auth: update user",
                Some(AuthError::UserNotFound),
                Some(AuthError::EmailAlreadyRegistered),
            )
        })
    }

    /// Creates the user and its first session atomically, so a failed session insert cannot
    /// leave a registered user behind without a session.
    async fn create_user_with_session(
        &self,
        email: &str,
        full_name: &str,
        password_hash: &str,
        session: NewSession,
    ) -> Result<User, AuthError> {
        with_tx(&self.pool, async |conn: &mut PgConnection| {
            let row = sqlx::query_as!(
                UserRow,
                r#"INSERT INTO users("email", "full_name", "password_hash")
                   VALUES ($1, $2, $3)
                   RETURNING "id", "email", "password_hash", "full_name", "created_at""#,
                email,
                full_name,
                password_hash
            )
            .fetch_one(&mut *conn)
            .await
            .map_err(|e| map_db_error(e, "auth: create user", None, Some(AuthError::EmailAlreadyRegistered)))?;
            insert_session(conn, row.id, &session).await?;
            Ok(User::from(row))
        })
        .await
    }

    async fn create_session(&self, user_id: Uuid, session: NewSession) -> Result<(), AuthError> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|e| map_db_error::<AuthError>(e, "auth: create session", None, None))?;
        insert_session(&mut conn, user_id, &session).await
    }

    async fn find_session_user_id(&self, token_hash: &str) -> Result<Uuid, AuthError> {
        sqlx::query_scalar!(
            r#"SELECT "user_id" FROM sessions WHERE "token_hash" = $1 AND "expires_at" > NOW()"#,
            token_hash
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|e| map_db_error(e, "auth: find session", Some(AuthError::SessionNotFound), None))
    }

    async fn delete_session_by_token_hash(&self, token_hash: &str) -> Result<(), AuthError> {
        sqlx::query!(r#"DELETE FROM sessions WHERE "token_hash" = $1"#, token_hash)
            .execute(&self.pool)
            .await
            .map(|_| ())
            .map_err(|e| map_db_error(e, "auth: delete session", None, None))
    }
}

async fn insert_session(conn: &mut PgConnection, user_id: Uuid, session: &NewSession) -> Result<(), AuthError> {
    sqlx::query!(
        r#"INSERT INTO sessions("user_id", "token_hash", "expires_at", "ip_address", "user_agent")
           VALUES ($1, $2, $3, $4, $5)"#,
        user_id,
        session.token_hash,
        session.expires_at,
        session.meta.ip_address,
        session.meta.user_agent
    )
    .execute(conn)
    .await
    .map(|_| ())
    .map_err(|e| map_db_error(e, "auth: create session", None, None))
}

#[cfg(test)]
#[cfg(feature = "integration")]
mod tests {
    use chrono::{Duration, Utc};
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::*;
    use crate::features::auth::errors::AuthError;
    use crate::features::auth::types::{NewSession, SessionMeta, UpdateMeInput};

    fn session(token_hash: &str, expires_in: Duration) -> NewSession {
        NewSession {
            token_hash: token_hash.to_string(),
            expires_at: Utc::now() + expires_in,
            meta: SessionMeta {
                ip_address: Some("203.0.113.7".into()),
                user_agent: None,
            },
        }
    }

    #[sqlx::test(migrator = "crate::db::MIGRATOR")]
    async fn create_user_with_session_and_find(pool: PgPool) {
        let repo = PostgresRepository::new(pool);
        let user = repo
            .create_user_with_session("a@example.com", "A", "hash", session("t1", Duration::days(1)))
            .await
            .unwrap();

        assert_eq!(repo.find_user_by_email("a@example.com").await.unwrap().id, user.id);
        assert_eq!(repo.find_user_by_id(user.id).await.unwrap().full_name, "A");
        assert_eq!(repo.find_session_user_id("t1").await.unwrap(), user.id);
    }

    #[sqlx::test(migrator = "crate::db::MIGRATOR")]
    async fn duplicate_email_is_a_conflict_and_leaves_no_session(pool: PgPool) {
        let repo = PostgresRepository::new(pool);
        repo.create_user_with_session("a@example.com", "A", "hash", session("t1", Duration::days(1)))
            .await
            .unwrap();

        let err = repo
            .create_user_with_session("a@example.com", "A2", "hash", session("t2", Duration::days(1)))
            .await
            .unwrap_err();
        assert!(matches!(err, AuthError::EmailAlreadyRegistered), "{err:?}");
        assert!(matches!(
            repo.find_session_user_id("t2").await,
            Err(AuthError::SessionNotFound)
        ));
    }

    #[sqlx::test(migrator = "crate::db::MIGRATOR")]
    async fn session_lookup_ignores_expired_and_deleted(pool: PgPool) {
        let repo = PostgresRepository::new(pool);
        let user = repo
            .create_user_with_session("a@example.com", "A", "hash", session("live", Duration::days(1)))
            .await
            .unwrap();
        repo.create_session(user.id, session("expired", Duration::days(-1)))
            .await
            .unwrap();

        assert!(matches!(
            repo.find_session_user_id("expired").await,
            Err(AuthError::SessionNotFound)
        ));
        repo.delete_session_by_token_hash("live").await.unwrap();
        assert!(matches!(
            repo.find_session_user_id("live").await,
            Err(AuthError::SessionNotFound)
        ));
    }

    #[sqlx::test(migrator = "crate::db::MIGRATOR")]
    async fn update_user_is_partial_and_maps_errors(pool: PgPool) {
        let repo = PostgresRepository::new(pool);
        let a = repo
            .create_user_with_session("a@example.com", "A", "hash", session("t1", Duration::days(1)))
            .await
            .unwrap();
        repo.create_user_with_session("b@example.com", "B", "hash", session("t2", Duration::days(1)))
            .await
            .unwrap();

        let updated = repo
            .update_user(
                a.id,
                UpdateMeInput {
                    email: None,
                    full_name: Some("A2".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            (updated.email.as_str(), updated.full_name.as_str()),
            ("a@example.com", "A2")
        );

        let taken = repo
            .update_user(
                a.id,
                UpdateMeInput {
                    email: Some("b@example.com".into()),
                    full_name: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(taken, AuthError::EmailAlreadyRegistered), "{taken:?}");

        let missing = repo
            .update_user(Uuid::new_v4(), UpdateMeInput::default())
            .await
            .unwrap_err();
        assert!(matches!(missing, AuthError::UserNotFound), "{missing:?}");
    }
}
