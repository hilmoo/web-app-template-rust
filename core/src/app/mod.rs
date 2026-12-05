mod db;
mod deps;
#[cfg(not(feature = "dev"))]
mod frontend;
#[cfg(feature = "dev")]
mod frontend_dev;
mod handler;
mod server;

use anyhow::Context;

use crate::config::Config;

pub use handler::router;

pub async fn run(cfg: Config) -> anyhow::Result<()> {
    let params = deps::setup_dependencies(cfg).await.context("initialization failed")?;
    let pool = params.pool.clone();

    let result = match router(&params) {
        Ok(app) => server::serve(&params.config, app).await,
        Err(err) => Err(err),
    };

    tracing::info!("Cleaning up resources...");
    pool.close().await;
    result
}
