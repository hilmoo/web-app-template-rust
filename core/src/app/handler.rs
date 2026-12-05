use std::any::Any;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use anyhow::Context as _;
use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use connectrpc::{ConnectError, ConnectRpcService, Router as ConnectRouter};
use connectrpc_reflection::{Reflector, install};
use futures_util::FutureExt as _;
use proto::connect::services::core::v1::{AUTH_SERVICE_SERVICE_NAME, AuthServiceExt as _};

use crate::features::{auth, health};
use crate::helper::{AccessPolicy, AuthInterceptor, HandlerParams, logging::ConnectLogger};

pub const ACCESS_INTERNAL_ONLY: AccessPolicy = &[];

const REFLECTION_PATHS: [&str; 2] = [
    "/grpc.reflection.v1.ServerReflection/ServerReflectionInfo",
    "/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo",
];

pub fn router(params: &HandlerParams) -> anyhow::Result<axum::Router> {
    let (service, service_names) = register_connect(params);
    let reflection = reflection_service(&service_names)?;

    let mut api = axum::Router::new();
    for path in REFLECTION_PATHS {
        api = api.route_service(path, reflection.clone());
    }
    let api = api.fallback_service(service).layer(middleware::from_fn(recover_panics));

    Ok(axum::Router::new()
        .merge(health::router())
        .nest("/api", api)
        .fallback_service(frontend_router()))
}

#[cfg(not(feature = "dev"))]
fn frontend_router() -> axum::Router {
    super::frontend::router()
}

#[cfg(feature = "dev")]
fn frontend_router() -> axum::Router {
    super::frontend_dev::router()
}

pub fn register_connect(params: &HandlerParams) -> (ConnectRpcService<ConnectRouter>, Vec<String>) {
    let auth_bundle = auth::provide(auth::Deps {
        pool: params.pool.clone(),
        secret: params.config.secret.clone(),
        is_prod: params.config.is_prod,
    });

    let routes = ConnectRouter::new();
    let routes = Arc::new(auth_bundle.handler).register(routes);
    let service_names = vec![AUTH_SERVICE_SERVICE_NAME.to_string()];

    let service = ConnectRpcService::new(routes)
        .with_interceptor(ConnectLogger)
        .with_interceptor(AuthInterceptor::new(
            auth_bundle.sessions,
            &params.config.service_secret,
            &[auth::ACCESS, ACCESS_INTERNAL_ONLY],
        ));

    (service, service_names)
}

fn reflection_service(service_names: &[String]) -> anyhow::Result<ConnectRpcService<ConnectRouter>> {
    let reflector = Reflector::from_descriptor_set_bytes(proto::DESCRIPTOR_SET)
        .context("invalid proto descriptor set")?
        .with_services(service_names.to_vec());
    Ok(ConnectRpcService::new(install(ConnectRouter::new(), reflector)))
}

async fn recover_panics(req: Request, next: Next) -> Response {
    let procedure = req.uri().path().to_string();
    match AssertUnwindSafe(next.run(req)).catch_unwind().await {
        Ok(response) => response,
        Err(panic) => {
            tracing::error!(
                procedure,
                panic = panic_message(panic.as_ref()),
                "connect handler panic"
            );
            ConnectError::internal("internal error").into_response()
        }
    }
}

fn panic_message(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic")
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use connectrpc_reflection::Reflector;
    use sqlx::postgres::PgPoolOptions;

    use super::{ACCESS_INTERNAL_ONLY, register_connect};
    use crate::config::Config;
    use crate::helper::HandlerParams;

    fn test_params() -> HandlerParams {
        let config = Config::from_lookup(|key| match key {
            "DATABASE_URL" => Some("postgresql://localhost/unused".into()),
            "SECRET" | "SERVICE_SECRET" => Some("test-secret".into()),
            _ => None,
        })
        .unwrap();
        HandlerParams {
            pool: PgPoolOptions::new()
                .connect_lazy("postgresql://localhost/unused")
                .unwrap(),
            config,
        }
    }

    #[tokio::test]
    async fn all_services_wired() {
        let registered: HashSet<String> = register_connect(&test_params()).1.into_iter().collect();

        let defined: Vec<String> = Reflector::from_descriptor_set_bytes(proto::DESCRIPTOR_SET)
            .unwrap()
            .service_names()
            .into_iter()
            .filter(|name| name.starts_with("services."))
            .collect();
        assert!(!defined.is_empty(), "no services.* service found in the descriptor set");
        for name in &defined {
            assert!(
                registered.contains(name),
                "service {name} is defined in proto but not wired"
            );
        }

        for (procedure, _) in ACCESS_INTERNAL_ONLY {
            let service = procedure.trim_start_matches('/').split('/').next().unwrap_or_default();
            assert!(
                registered.contains(service),
                "access policy references unwired service {service}"
            );
        }
    }
}
