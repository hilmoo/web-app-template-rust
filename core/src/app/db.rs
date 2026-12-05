use anyhow::Context;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

use crate::config::Config;

pub async fn init_db(cfg: &Config) -> anyhow::Result<PgPool> {
    PgPoolOptions::new()
        .connect(&cfg.database_url)
        .await
        .context("failed to connect to DB")
}
