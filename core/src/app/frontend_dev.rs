use axum::Router;
use axum::body::Body;
use axum::http::{HeaderValue, Request, StatusCode, Version, header};
use axum::response::{IntoResponse, Response};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

// Production serves the SPA from rust-embed; the dev proxy never touches it.
use rust_embed as _;

const VITE_ADDR: &str = "localhost:3000";

pub fn router() -> Router {
    Router::new().fallback(proxy)
}

async fn proxy(req: Request<Body>) -> Response {
    match forward(req).await {
        Ok(response) => response,
        Err(err) => {
            tracing::warn!(error = %err, "frontend dev proxy failed");
            StatusCode::BAD_GATEWAY.into_response()
        }
    }
}

async fn forward(mut req: Request<Body>) -> anyhow::Result<Response> {
    let stream = TcpStream::connect(VITE_ADDR).await?;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });

    let client_upgrade = hyper::upgrade::on(&mut req);
    *req.version_mut() = Version::HTTP_11;
    req.headers_mut()
        .insert(header::HOST, HeaderValue::from_static(VITE_ADDR));

    let mut res = sender.send_request(req).await?;
    if res.status() == StatusCode::SWITCHING_PROTOCOLS {
        let upstream_upgrade = hyper::upgrade::on(&mut res);
        tokio::spawn(async move {
            if let (Ok(client), Ok(upstream)) = (client_upgrade.await, upstream_upgrade.await) {
                let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(client), &mut TokioIo::new(upstream)).await;
            }
        });
    }
    Ok(res.map(Body::new))
}
