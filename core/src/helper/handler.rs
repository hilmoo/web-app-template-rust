use sqlx::PgPool;
use uuid::Uuid;

use super::error::AppError;
use crate::config::Config;

#[derive(Clone)]
pub struct HandlerParams {
    pub pool: PgPool,
    pub config: Config,
}

#[expect(dead_code, reason = "for RPCs that take an id string; none exists yet")]
pub fn str_to_uuid(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| AppError::bad_request().with_reason(format!("invalid id: {s}")))
}
