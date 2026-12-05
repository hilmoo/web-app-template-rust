use thiserror::Error;

use crate::helper::{AppError, DbInternal};

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("user not found")]
    UserNotFound,
    #[error("invalid credentials")]
    InvalidCredentials,
    #[error("email already registered")]
    EmailAlreadyRegistered,
    #[error("session not found")]
    SessionNotFound,
    #[error("{op}: {source}")]
    Internal {
        op: &'static str,
        #[source]
        source: anyhow::Error,
    },
}

impl AuthError {
    pub fn internal(op: &'static str, source: impl Into<anyhow::Error>) -> Self {
        Self::Internal {
            op,
            source: source.into(),
        }
    }
}

impl From<DbInternal> for AuthError {
    fn from(e: DbInternal) -> Self {
        Self::internal(e.op, e.source)
    }
}

impl From<AuthError> for AppError {
    fn from(err: AuthError) -> Self {
        let base = match &err {
            AuthError::UserNotFound => AppError::not_found()
                .with_id("USER_NOT_FOUND")
                .with_reason("user not found"),
            AuthError::InvalidCredentials => AppError::unauthorized()
                .with_id("AUTH_INVALID_CREDENTIALS")
                .with_reason("invalid email or password"),
            AuthError::EmailAlreadyRegistered => AppError::conflict()
                .with_id("AUTH_EMAIL_ALREADY_REGISTERED")
                .with_reason("email already registered"),
            AuthError::SessionNotFound => AppError::unauthorized()
                .with_id("AUTH_SESSION_NOT_FOUND")
                .with_reason("authentication required"),
            AuthError::Internal { .. } => AppError::internal().with_reason("internal error"),
        };
        base.with_error(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_errors_hide_details() {
        let app = AppError::from(AuthError::internal(
            "auth: find user",
            anyhow::anyhow!("pg: connection refused"),
        ));
        assert_eq!(app.reason, "internal error");
        assert!(app.debug.as_deref().unwrap().contains("connection refused"));
        let wire = app.into_connect();
        let body = String::from_utf8(wire.to_json().to_vec()).unwrap();
        assert!(!body.contains("connection refused"), "{body}");
    }
}
