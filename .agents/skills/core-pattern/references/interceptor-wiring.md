# Router, Interceptors & Wiring

All composition happens in `core/src/app`. It is the only module that imports every feature,
and the only place features are connected to each other.

## Startup Flow

```
main.rs → cmd::run()                         # load config, init tracing, clap parse
  serve → app::run(cfg)
    deps::setup_dependencies()               # PgPool → helper::HandlerParams { pool, config }
    handler::router(&params)                 # axum router: health, /api (connect), frontend
    server::serve()                          # hyper accept loop: HTTP/1.1 + h2c, header timeout 10s
    shutdown                                 # SIGINT/SIGTERM → graceful shutdown (10s), then pool.close()
```

`helper::HandlerParams` is the **infra container** (`pool`, `config`). Only `app` (and `helper`
itself) touch it; features get their own `Deps`.

## Router Layout (`app/handler.rs`)

```rust
axum::Router::new()
    .merge(health::router())                  // GET /api/health → 204, used by the `healthcheck` command
    .nest("/api", api)                        // Connect services + gRPC reflection (prefix stripped)
    .fallback_service(frontend_router())      // embedded SPA (prod) / Vite proxy (--features dev)
```

`api` holds the reflection routes (`/grpc.reflection.v1[alpha].ServerReflection/ServerReflectionInfo`,
registered without interceptors, as before) and falls back to the interceptor-wrapped connect
service. A panic in any handler is caught by the `recover_panics` layer, logged with the
procedure, and returned as `internal "internal error"`; it is always on.

New RPC services go on the connect router in `register_connect`. Plain HTTP endpoints are rare —
follow `features/health` (a `router()` function) and merge them before the frontend fallback.

## Interceptor Chain (ordered)

```rust
let service = ConnectRpcService::new(routes)
    .with_interceptor(ConnectLogger)                 // 1. request log + error log (once per call), outermost
    .with_interceptor(AuthInterceptor::new(          // 2. authenticate + enforce the access policy
        auth_bundle.sessions,                        //    consumer-side helper::SessionResolver
        &params.config.service_secret,
        &[auth::ACCESS, thing::ACCESS, ACCESS_INTERNAL_ONLY],
    ));
```

Order matters: the logger wraps auth so rejected calls are logged too. `with_interceptor` runs
outermost-first. Auth runs for unary and streaming calls (`intercept_streaming` too), so a
streaming RPC added later is protected by default.

## Registering a Feature

```rust
pub fn register_connect(params: &HandlerParams) -> (ConnectRpcService<ConnectRouter>, Vec<String>) {
    let auth_bundle = auth::provide(auth::Deps {
        pool: params.pool.clone(),
        secret: params.config.secret.clone(),
        is_prod: params.config.is_prod,
    });
    let thing_handler = thing::provide(thing::Deps { pool: params.pool.clone() });

    let routes = ConnectRouter::new();
    let routes = Arc::new(auth_bundle.handler).register(routes);   // generated `<Service>Ext::register`
    let routes = Arc::new(thing_handler).register(routes);
    let service_names = vec![
        AUTH_SERVICE_SERVICE_NAME.to_string(),
        THING_SERVICE_SERVICE_NAME.to_string(),
    ];

    let service = ConnectRpcService::new(routes)
        .with_interceptor(ConnectLogger)
        .with_interceptor(AuthInterceptor::new(/* … */));
    (service, service_names)
}
```

**Rules:**

- Every proto service in a `services.*` package must be registered — `all_services_wired` decodes the committed descriptor set (`proto/gen/rust/descriptor.binpb`) and enforces it (and fails if it finds no service at all).
- Every procedure in `ACCESS_INTERNAL_ONLY` must belong to a registered service (same test).
- Build `Deps` from `params`; pass config **values** (`secret`, `is_prod`), not the whole `Config`.
- One interceptor chain for every service — don't give one service a different chain.
- Reflection is built from the registered service names; add a name to `service_names` when you register a service.

## Access Policy

```rust
pub enum Access {
    Authenticated, // default: user session cookie OR service secret
    Public,        // no credentials; stale credentials are ignored
    Service,       // service secret only; user sessions rejected (permission_denied)
}
pub type AccessPolicy = &'static [(&'static str, Access)];
```

| Procedure needs… | Declare in |
|---|---|
| Logged-in user (default) | nothing |
| No auth (login, register, public read) | `features/<feature>/access.rs` → `Access::Public` |
| Service-to-service only | `app::ACCESS_INTERNAL_ONLY` (or the feature's `access.rs`) → `Access::Service` |

Policies are const slices keyed by the generated `<SERVICE>_<RPC>_SPEC.procedure` string, so there
is no global state; `AuthInterceptor::new` merges the slices into a `HashMap`. New procedures are
protected by default; only list exceptions.

### Credentials

- **User:** `session` cookie (`helper::SESSION_COOKIE_NAME`), resolved via `helper::SessionResolver`.
- **Service:** `Authorization: Bearer <SERVICE_SECRET>` (constant-time compare, an empty secret never matches); may add `X-User-Id: <uuid>` to act as a user.

`AuthInterceptor::authenticate(procedure, headers)` is a plain async method and holds all the
rules; its table test covers valid/unknown session, no credentials, public with/without stale
cookie, service secret, wrong secret, acting as a user, and service-only access.

## Reading the Caller in Handlers

```rust
let user_id = user_id_from_ctx(ctx)?;   // session user, or X-User-Id for service callers

ctx.extensions().get::<Principal>()      // when you need to know it's a service call
```

- The interceptor inserts `Principal { service, user_id: Option<Uuid> }` into the request extensions; read it only through the helpers — never re-parse cookies/headers for identity in a feature.
- Exception: transport work on the raw token (logout deletes the session) uses `helper::session_token_from_headers`.
- Request metadata (peer IP from `ctx.peer_addr()`, `User-Agent`) is read in the handler and passed to the service as plain values. The server inserts `connectrpc::PeerAddr` per connection, so the IP is the socket peer.
- Response cookies/headers: `Response::new(body).try_with_header(SET_COOKIE, value)`.

## Consumer-Side Trait Pattern

When infra (the interceptor) or one feature needs something from another feature, the
**consumer** declares a narrow trait; the provider implements it; `app` wires them.

```rust
// helper/auth.rs — consumer declares
#[async_trait]
pub trait SessionResolver: Send + Sync {
    async fn user_id_by_token(&self, token: &str) -> anyhow::Result<Uuid>;
}
```

```rust
// features/auth/service_session.rs — provider implements
#[async_trait]
impl SessionResolver for AuthService { /* … */ }
```

```rust
// app/handler.rs — the only place that sees both
AuthInterceptor::new(auth_bundle.sessions, /* … */)   // Arc<dyn SessionResolver>
```

Feature-to-feature works the same way: feature B declares `trait UserLookup` in its own module
and takes an `Arc<dyn UserLookup>` in `Deps`; `app` passes feature A's service.

**Rules:**

- The trait lives in the consumer module, with only the methods it calls.
- Features never import other features; `helper` never imports features (the boundary script enforces both).
- Cross-feature calls get a timeout (`tokio::time::timeout`) if they hit the network.

## Anti-Patterns

| Anti-pattern | Fix |
|---|---|
| Feature handler parses the session cookie to find the user | `user_id_from_ctx(ctx)?` |
| Feature imports another feature | Consumer-side trait in `Deps`, wired in `app` |
| `helper` imports a feature | Declare the trait in `helper`, pass the implementation from `app` |
| Listing an authenticated procedure in `ACCESS` "to be explicit" | Only list exceptions |
| Feature receives `HandlerParams` / the full `Config` | Feature `Deps` with only the fields used |
| New service missing from `register_connect` | Register it; `all_services_wired` will fail otherwise |
| Registering reflection or other routes behind the auth chain by accident | Mount them on `api` next to the reflection routes |
