use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;

pub const HEALTH_PATH: &str = "/api/health";

pub fn router() -> Router {
    Router::new().route(HEALTH_PATH, get(health_check))
}

async fn health_check() -> StatusCode {
    StatusCode::NO_CONTENT
}
