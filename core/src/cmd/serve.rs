use crate::app;
use crate::config::Config;

pub async fn run(cfg: Config) -> anyhow::Result<()> {
    tracing::info!("Starting application server...");
    app::run(cfg).await
}
