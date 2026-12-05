use std::time::Duration;

use anyhow::{Context, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::config::Config;
use crate::features::health::HEALTH_PATH;

const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

pub async fn run(cfg: &Config) -> anyhow::Result<()> {
    let status = tokio::time::timeout(CLIENT_TIMEOUT, request_status(cfg.listen_port))
        .await
        .context("healthcheck failed: timed out")?
        .context("healthcheck failed")?;
    if status != 204 {
        bail!("healthcheck failed: unexpected status code {status}");
    }
    Ok(())
}

async fn request_status(port: u16) -> anyhow::Result<u16> {
    let mut stream = TcpStream::connect(("localhost", port)).await?;
    let request = format!("GET {HEALTH_PATH} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;

    let mut head = Vec::new();
    stream.take(1024).read_to_end(&mut head).await?;
    let head = String::from_utf8_lossy(&head);
    head.lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .context("malformed HTTP response")
}
