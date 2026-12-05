use anyhow::Context;

use super::db::init_db;
use crate::config::Config;
use crate::helper::HandlerParams;

pub async fn setup_dependencies(cfg: Config) -> anyhow::Result<HandlerParams> {
    let pool = init_db(&cfg).await.context("failed to initialize database")?;
    Ok(HandlerParams { pool, config: cfg })
}
