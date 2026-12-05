use std::sync::Arc;

use sqlx::PgPool;

use super::handler::AuthHandler;
use super::repository::PostgresRepository;
use super::service::AuthService;
use crate::helper::SessionResolver;

pub struct Deps {
    pub pool: PgPool,
    pub secret: String,
    pub is_prod: bool,
}

pub struct Bundle {
    pub handler: AuthHandler,
    pub sessions: Arc<dyn SessionResolver>,
}

#[must_use]
pub fn provide(d: Deps) -> Bundle {
    let repo = Arc::new(PostgresRepository::new(d.pool));
    let svc = Arc::new(AuthService::new(repo, d.secret));
    Bundle {
        handler: AuthHandler::new(svc.clone(), d.is_prod),
        sessions: svc,
    }
}
