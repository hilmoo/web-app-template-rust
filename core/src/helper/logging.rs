use std::fs::OpenOptions;
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use connectrpc::interceptor::{UnaryRequest, UnaryResponse};
use connectrpc::{ConnectError, ErrorCode, Interceptor, Next};
use tracing::Level;
use tracing_subscriber::Layer as _;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::fmt::writer::BoxMakeWriter;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

use super::error::AppError;

pub fn init(level: &str, output: &str) -> anyhow::Result<()> {
    let level = parse_level(level)?;
    let writer = match output.to_ascii_lowercase().as_str() {
        "" | "stdout" => BoxMakeWriter::new(io::stdout),
        "stderr" => BoxMakeWriter::new(io::stderr),
        _ => {
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(output)
                .map_err(|e| anyhow::anyhow!("open log output {output:?}: {e}"))?;
            BoxMakeWriter::new(Mutex::new(file))
        }
    };
    let filter = Targets::new()
        .with_default(level)
        .with_target("sqlx", LevelFilter::WARN);
    let layer = tracing_subscriber::fmt::layer()
        .json()
        .with_writer(writer)
        .with_current_span(false)
        .with_span_list(false)
        .with_filter(filter);
    tracing_subscriber::registry()
        .with(layer)
        .try_init()
        .map_err(|e| anyhow::anyhow!("install logger: {e}"))
}

fn parse_level(level: &str) -> anyhow::Result<LevelFilter> {
    match level.to_ascii_lowercase().as_str() {
        "debug" => Ok(LevelFilter::DEBUG),
        "info" => Ok(LevelFilter::INFO),
        "warn" => Ok(LevelFilter::WARN),
        "error" => Ok(LevelFilter::ERROR),
        _ => Err(anyhow::anyhow!("parse log level {level:?}")),
    }
}

/// Logs every unary call once as `connect_request`. Handlers must not log the errors they return.
pub struct ConnectLogger;

#[async_trait]
impl Interceptor for ConnectLogger {
    async fn intercept_unary(&self, req: UnaryRequest, next: Next<'_>) -> Result<UnaryResponse, ConnectError> {
        let method = req.ctx.path().unwrap_or_default().to_string();
        let started = Instant::now();
        let result = next.run(req).await;
        log_request(&method, started.elapsed(), result.as_ref().err());
        result
    }
}

fn level_for(err: Option<&ConnectError>) -> Level {
    match err.map(|e| e.code) {
        None => Level::DEBUG,
        Some(
            ErrorCode::Internal
            | ErrorCode::Unknown
            | ErrorCode::DataLoss
            | ErrorCode::Unimplemented
            | ErrorCode::Unavailable,
        ) => Level::ERROR,
        Some(_) => Level::WARN,
    }
}

fn log_request(method: &str, latency: Duration, err: Option<&ConnectError>) {
    let code = err.map_or("ok", |e| e.code.as_str());
    let error_msg = err.map(|e| e.message.as_deref().unwrap_or_default());
    let source = err.and_then(ConnectError::source_arc);
    let app = source.as_ref().and_then(|s| s.downcast_ref::<AppError>());
    let details = app
        .filter(|a| !a.details.is_empty())
        .and_then(|a| serde_json::to_string(&a.details).ok());
    let error_code = app.map(|a| a.kind.http_status());
    let error_reason = app.map(|a| a.reason.as_str());
    let error_debug = app.and_then(|a| a.debug.as_deref());
    let error_id = app.and_then(|a| a.id);

    macro_rules! emit {
        ($level:expr) => {
            tracing::event!(
                $level,
                method,
                latency = ?latency,
                connect_code = code,
                error_msg,
                error.id = error_id,
                error.reason = error_reason,
                error.code = error_code,
                error.debug = error_debug,
                error.details = details.as_deref(),
                "connect_request"
            )
        };
    }
    match level_for(err) {
        Level::ERROR => emit!(Level::ERROR),
        Level::WARN => emit!(Level::WARN),
        _ => emit!(Level::DEBUG),
    }
}
