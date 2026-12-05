# Error Flow

Every error travels one path: a `<Feature>Error` enum inside the feature, converted to an
`AppError` with `?` in the handler, turned into a `ConnectError` by `AppError::into_connect`
exactly once, and logged exactly once by the `ConnectLogger` interceptor.

## The Chain

```
Repository               Service                 Handler                             Interceptor
   │                        │                       │                                     │
   ├─ RowNotFound           │                       │                                     │
   │  → <Feat>Error::NotFound                       │                                     │
   ├─ unique violation      │                       │                                     │
   │  → <Feat>Error::AlreadyExists (all via helper::map_db_error)                         │
   ├─ other DB error        │                       │                                     │
   │  → <Feat>Error::Internal { op, source }        │                                     │
   └───────────────────────→│                       │                                     │
                            ├─ ownership → NotFound │                                     │
                            ├─ business rule → <Feat>Error::<Rule>                        │
                            └──────────────────────→│                                     │
                                                    │ `?` → From<<Feat>Error> for AppError │
                                                    │   exhaustive match → AppError::x().with_id(CODE)│
                                                    │ trait method: .map_err(AppError::into_connect)  │
                                                    │   ├─ ConnectError::new(code, generic message)   │
                                                    │   ├─ ErrorInfo / BadRequest details             │
                                                    │   └─ AppError kept as the ConnectError source   │
                                                    └─────────────────────────────────────→│
                                                                  ConnectLogger logs the call once, reading
                                                                  id/reason/debug/details from the source
                                                                  (level by Connect code)
```

## Stage 1: Repository — map through `helper::map_db_error`

```rust
async fn find_by_id(&self, id: Uuid) -> Result<Thing, ThingError> {
    sqlx::query_as!(ThingRow, r#"SELECT … FROM things WHERE "id" = $1"#, id)
        .fetch_one(&self.pool)
        .await
        .map(Thing::from)
        .map_err(|e| map_db_error(e, "thing: find", Some(ThingError::NotFound), None))
}

async fn create(&self, input: CreateThingInput) -> Result<Thing, ThingError> {
    sqlx::query_as!(ThingRow, r#"INSERT … RETURNING …"#, input.name)
        .fetch_one(&self.pool)
        .await
        .map(Thing::from)
        .map_err(|e| map_db_error(e, "thing: create", None, Some(ThingError::AlreadyExists)))
}
```

`map_db_error(err, op, not_found, conflict)` where the feature error implements
`From<DbInternal>`: `sqlx::Error::RowNotFound` → `not_found`, a unique violation (SQLSTATE
`23505`) → `conflict`, anything else → `E::from(DbInternal { op, source })`. Pass `None` for a
variant the call cannot produce (then the error falls through to `Internal`).

**Rules:**

- Every sqlx call's error goes through `map_db_error`; no hand-rolled `RowNotFound` or SQLSTATE checks in repositories.
- `op` is `"<feature>: <operation>"`.
- FK / not-null / check violations are not mapped by the helper; handle one explicitly only when the client must see it.
- Never return a raw `sqlx::Error` upward; never import `AppError` / `connectrpc` here.

## Stage 2: Service — semantic validation + variants

```rust
async fn get(&self, user_id: Uuid, id: Uuid) -> Result<Thing, ThingError> {
    let item = self.repo.find_by_id(id).await?;       // variant or Internal passes through
    if item.user_id != user_id {
        return Err(ThingError::NotFound);              // ownership → not-found
    }
    Ok(item)
}

async fn login(&self, input: LoginInput) -> Result<AuthResult, AuthError> {
    let user = match self.repo.find_user_by_email(&input.email).await {
        Err(AuthError::UserNotFound) => return Err(AuthError::InvalidCredentials), // don't reveal which part was wrong
        other => other?,
    };
    // …
}
```

**Rules:**

- Return variants or repository errors as they are; add context with `ThingError::internal("thing: <op>", source)` only for non-database failures produced here (hashing, token generation).
- Ownership failure → `NotFound`, never `Forbidden`.
- Services may translate one variant into another (`UserNotFound` → `InvalidCredentials`) — that is a business decision.
- Never log and return. Log only best-effort side effects you swallow (cache, events).

## Stage 3: Handler — `?` and one conversion

```rust
async fn get(&self, ctx: &RequestContext, req: ThingGetRequest) -> Result<Response<ThingGetResponse>, AppError> {
    let user_id = user_id_from_ctx(ctx)?;       // helper errors are AppError
    let id = str_to_uuid(&req.thing_id)?;
    let item = self.svc.get(user_id, id).await?; // ThingError → AppError via From
    Ok(Response::new(/* … */))
}

// trait impl
self.get(&ctx, request.to_owned_message()).await.map_err(AppError::into_connect)
```

| Error source | How to handle |
|---|---|
| `user_id_from_ctx`, `str_to_uuid`, `validate_payload` (already `AppError`) | `?` |
| Anything returned by the service (`ThingError`) | `?` (the `From` impl maps it) |

Never `match` on a feature error in a handler. Never build `ConnectError` by hand.

## Stage 4: `From<ThingError> for AppError` — the only variant → AppError mapping

```rust
impl From<ThingError> for AppError {
    fn from(err: ThingError) -> Self {
        let base = match &err {
            ThingError::NotFound => AppError::not_found().with_id("THING_NOT_FOUND").with_reason("thing not found"),
            ThingError::QuotaExceeded => AppError::conflict().with_id("THING_QUOTA_EXCEEDED").with_reason("quota exceeded"),
            ThingError::Internal { .. } => AppError::internal().with_reason("internal error"),
        };
        base.with_error(err)
    }
}
```

**Rules:**

- The `match` is **exhaustive** — no `_` arm. Adding a variant without a mapping is a compile error.
- `with_id` = stable SCREAMING_SNAKE code (`<FEATURE>_<PROBLEM>`, logs only); `with_reason` = user-safe message the frontend shows.
- `with_error(err)` records the error and its cause chain as `debug` (logs only, never sent) and keeps it as the source.
- `Internal` always gets the generic reason, so internals never leak to the client.

### Variant → AppError mapping

| Meaning | Constructor | Connect code | HTTP (herodot value) |
|---|---|---|---|
| Not found / not owned | `AppError::not_found()` | `not_found` | 404 |
| Semantic bad input | `AppError::bad_request()` | `invalid_argument` | 400 |
| Bad credentials / no session | `AppError::unauthorized()` | `unauthenticated` | 401 |
| Authenticated but not allowed (non-ownership) | `AppError::forbidden()` | `permission_denied` | 403 |
| Already exists / conflict | `AppError::conflict()` | `failed_precondition` | 409 |
| Business rule / state / quota | `AppError::conflict()` (distinct `with_id`) | `failed_precondition` | 409 |
| Upstream / unexpected | `AppError::internal()` | `internal` | 500 |

The wire status is whatever the Connect protocol assigns to the code; the HTTP column is the
herodot value kept for logs (`error.code`). The `message` on the wire is the fixed text of the
constructor (e.g. "The requested resource could not be found"). The frontend tells same-code
errors apart by the `reason` in the `google.rpc.ErrorInfo` detail.

Current `auth` mappings: `UserNotFound` → not_found `USER_NOT_FOUND`; `InvalidCredentials` →
unauthorized `AUTH_INVALID_CREDENTIALS`; `EmailAlreadyRegistered` → conflict
`AUTH_EMAIL_ALREADY_REGISTERED`; `SessionNotFound` → unauthorized `AUTH_SESSION_NOT_FOUND`; `Internal`
→ internal.

## Error enum declaration

```rust
#[derive(Debug, Error)]
pub enum ThingError {
    #[error("thing not found")]
    NotFound,
    #[error("thing already exists")]
    AlreadyExists,
    #[error("thing quota exceeded")]
    QuotaExceeded,
    #[error("{op}: {source}")]
    Internal { op: &'static str, #[source] source: anyhow::Error },
}

impl From<DbInternal> for ThingError {
    fn from(e: DbInternal) -> Self {
        Self::Internal { op: e.op, source: e.source.into() }
    }
}
```

- Variant names describe the outcome (`NotFound`, `QuotaExceeded`); messages are lowercase, no punctuation.
- Every feature enum has `Internal { op, source }` and `From<DbInternal>`.
- Keep variants payload-free unless the log needs the detail (`#[error("{0}")]`); the id of a missing row belongs in `debug` logs only.

## Where the log fields come from

`AppError::into_connect()` builds the wire error and attaches the `AppError` itself as the
`ConnectError` source (never serialized). `ConnectLogger` downcasts that source and logs
`error.id`, `error.reason`, `error.code`, `error.debug`, `error.details` next to `method`,
`latency`, `connect_code` and `error_msg`, so nothing in a handler has to remember to record anything.

## Anti-Patterns

| Anti-pattern | Why | Correct |
|---|---|---|
| `tracing::error!(…); return Err(e)` | Logged twice (here + `ConnectLogger`) | `return Err(e)` |
| `match err { ThingError::X => return Err(ConnectError::…) }` in a handler | Duplicates the `From` impl, bypasses `into_connect` | `?` |
| `AppError::not_found()` returned from a service or repository | Data/business layer knows transport | Return a variant; map in `From<ThingError> for AppError` |
| `_ =>` arm in the `From` impl | Silences the exhaustiveness check | List every variant |
| `with_reason(err.to_string())` | Leaks internals to the client | `with_reason("safe message")` + `with_error(err)` |
| Returning `forbidden()` for someone else's resource | Leaks existence | `not_found()` |
| Calling `into_connect()` twice / in a helper | Details and source would be duplicated | Convert once, in the trait method |
