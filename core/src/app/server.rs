use std::future::Future;
use std::time::Duration;

use anyhow::Context;
use connectrpc::PeerAddr;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tower::ServiceExt as _;

use crate::config::Config;

const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn serve(cfg: &Config, app: axum::Router) -> anyhow::Result<()> {
    let addr = format!("{}:{}", cfg.listen_host, cfg.listen_port);
    let listener = TcpListener::bind((cfg.listen_host.as_str(), cfg.listen_port))
        .await
        .with_context(|| format!("server failed: listen on {addr}"))?;
    tracing::info!(addr, "Starting server");

    serve_until(listener, app, shutdown_signal()).await;
    Ok(())
}

async fn serve_until(listener: TcpListener, app: axum::Router, shutdown: impl Future<Output = ()>) {
    let mut builder = auto::Builder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT);
    let graceful = GracefulShutdown::new();
    tokio::pin!(shutdown);

    loop {
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(conn) => conn,
                Err(err) => {
                    tracing::warn!(error = %err, "failed to accept connection");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            () = &mut shutdown => break,
        };

        let app = app.clone();
        let service = TowerToHyperService::new(tower::service_fn(
            move |mut req: http::Request<hyper::body::Incoming>| {
                req.extensions_mut().insert(PeerAddr(peer));
                app.clone().oneshot(req)
            },
        ));
        let conn = builder.serve_connection_with_upgrades(TokioIo::new(stream), service);
        let conn = graceful.watch(conn.into_owned());
        tokio::spawn(async move {
            if let Err(err) = conn.await {
                tracing::debug!(error = %err, "connection closed with error");
            }
        });
    }

    tracing::info!("Interrupt received, beginning graceful shutdown...");
    if tokio::time::timeout(GRACEFUL_SHUTDOWN_TIMEOUT, graceful.shutdown())
        .await
        .is_ok()
    {
        tracing::info!("Server shut down cleanly");
    } else {
        tracing::warn!("Server shutdown timed out, forcing stop");
    }
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};

    let (Ok(mut sigterm), Ok(mut sigint)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else {
        tracing::error!("failed to install signal handlers");
        std::future::pending::<()>().await;
        return;
    };
    tokio::select! {
        _ = sigterm.recv() => {},
        _ = sigint.recv() => {},
    }
}

#[cfg(test)]
#[cfg(feature = "integration")]
mod tests {
    use sqlx::PgPool;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::sync::oneshot;

    use super::serve_until;
    use crate::app::router;
    use crate::config::Config;
    use crate::helper::HandlerParams;

    const AUTH: &str = "/api/services.core.v1.AuthService";

    struct Reply {
        status: u16,
        headers: String,
        body: String,
    }

    async fn post(addr: std::net::SocketAddr, path: &str, cookie: Option<&str>, body: &str) -> Reply {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let cookie = cookie.map_or_else(String::new, |c| format!("Cookie: {c}\r\n"));
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: test\r\nUser-Agent: it-test\r\nContent-Type: application/json\r\n{cookie}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        Reply {
            status,
            headers: head.to_string(),
            body: body.to_string(),
        }
    }

    fn session_cookie(reply: &Reply) -> String {
        let line = reply
            .headers
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
            .unwrap();
        line.split_once(':')
            .unwrap()
            .1
            .trim()
            .split(';')
            .next()
            .unwrap()
            .to_string()
    }

    #[sqlx::test(migrator = "crate::db::MIGRATOR")]
    async fn register_me_logout_through_the_real_server(pool: PgPool) {
        let config = Config::from_lookup(|key| match key {
            "DATABASE_URL" => Some("postgresql://unused".into()),
            "SECRET" | "SERVICE_SECRET" => Some("test-secret".into()),
            _ => None,
        })
        .unwrap();
        let app = router(&HandlerParams {
            pool: pool.clone(),
            config,
        })
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let server = tokio::spawn(serve_until(listener, app, async {
            let _ = stopped.await;
        }));

        let invalid = post(addr, &format!("{AUTH}/AuthRegister"), None, r#"{"email":"bad"}"#).await;
        assert_eq!(invalid.status, 400);
        assert!(invalid.body.contains("fieldViolations"), "{}", invalid.body);

        let register = post(
            addr,
            &format!("{AUTH}/AuthRegister"),
            None,
            r#"{"email":"a@example.com","fullName":"A","password":"pw"}"#,
        )
        .await;
        assert_eq!(register.status, 200, "{}", register.body);
        let cookie = session_cookie(&register);

        let ip: Option<String> = sqlx::query_scalar("SELECT ip_address FROM sessions LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        let agent: Option<String> = sqlx::query_scalar("SELECT user_agent FROM sessions LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(ip.as_deref(), Some("127.0.0.1"));
        assert_eq!(agent.as_deref(), Some("it-test"));

        let me = post(addr, &format!("{AUTH}/AuthMe"), Some(&cookie), "{}").await;
        assert_eq!(me.status, 200);
        assert!(me.body.contains("a@example.com"), "{}", me.body);

        let anonymous = post(addr, &format!("{AUTH}/AuthMe"), None, "{}").await;
        assert_eq!(anonymous.status, 401);

        let logout = post(addr, &format!("{AUTH}/AuthLogout"), Some(&cookie), "{}").await;
        assert_eq!(logout.status, 200);
        let after = post(addr, &format!("{AUTH}/AuthMe"), Some(&cookie), "{}").await;
        assert_eq!(after.status, 401);

        stop.send(()).unwrap();
        server.await.unwrap();
    }
}
