# Feature Module Template

Scaffolding for a new feature in `core/src/features/<feature>/`. Replace `<feature>` with the
module name (e.g. `note`), `<Feature>` with PascalCase (e.g. `Note`) and `<FEATURE>` with
SCREAMING_SNAKE (e.g. `NOTE`). Start from
[reference-feature-note.md](reference-feature-note.md) for the minimal shape; this file adds
the extras: pagination, partial updates, transactions, caller metadata, extra providers.

Paths used throughout:

```rust
use proto::connect::services::core::v1::<Feature>Service as <Feature>ServiceRpc; // generated server trait
use proto::messages::services::core::v1::{<Feature>GetRequest, <Feature>GetResponse, /* … */};
use proto::messages::models::v1::<Feature> as Proto<Feature>;                   // generated model

use crate::helper::{AppError, map_db_error, str_to_uuid, user_id_from_ctx, validate_payload, with_tx};
```

---

## File: `types.rs`

```rust
#[derive(Debug, Clone)]
pub struct <Feature> {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct Create<Feature>Input {
    pub name: String,
    pub note: Option<String>,
}

/// A partial update; `None` fields are left unchanged.
#[derive(Debug, Clone, Default)]
pub struct Update<Feature>Input {
    pub name: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub struct <Feature>List {
    pub items: Vec<<Feature>>,
    pub total: i64,
}
```

**Rules:** no `proto`, `connectrpc`, `AppError`, `sqlx` here. IDs are `Uuid`, timestamps
`DateTime<Utc>`, nullable columns and "optional input" are `Option<T>`; never use a sentinel
(`Uuid::nil()`, `""`, `-1`) to mean "absent".

---

## File: `repository.rs`

```rust
#[async_trait]
pub trait Repository: Send + Sync {
    async fn count(&self, user_id: Uuid) -> Result<i64, <Feature>Error>;
    async fn list(&self, user_id: Uuid, page: Page) -> Result<Vec<<Feature>>, <Feature>Error>;
    async fn find_by_id(&self, id: Uuid) -> Result<<Feature>, <Feature>Error>;
    async fn create(&self, user_id: Uuid, input: Create<Feature>Input) -> Result<<Feature>, <Feature>Error>;
    async fn update(&self, id: Uuid, input: Update<Feature>Input) -> Result<<Feature>, <Feature>Error>;
    async fn delete(&self, id: Uuid) -> Result<(), <Feature>Error>;
}

pub struct PostgresRepository {
    pool: PgPool,
}

struct <Feature>Row { /* one field per selected column, same names, sqlx-inferred types */ }

impl From<<Feature>Row> for <Feature> { /* field-by-field */ }

#[async_trait]
impl Repository for PostgresRepository {
    async fn count(&self, user_id: Uuid) -> Result<i64, <Feature>Error> {
        sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM <feature>s WHERE "user_id" = $1"#, user_id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| map_db_error(e, "<feature>: count", None, None))
    }

    async fn list(&self, user_id: Uuid, page: Page) -> Result<Vec<<Feature>>, <Feature>Error> {
        sqlx::query_as!(
            <Feature>Row,
            r#"SELECT "id", "user_id", "name", "note", "created_at", "updated_at"
               FROM <feature>s WHERE "user_id" = $1
               ORDER BY "created_at" DESC LIMIT $2 OFFSET $3"#,
            user_id,
            page.size,
            page.offset()
        )
        .fetch_all(&self.pool)
        .await
        .map(|rows| rows.into_iter().map(<Feature>::from).collect())
        .map_err(|e| map_db_error(e, "<feature>: list", None, None))
    }

    async fn update(&self, id: Uuid, input: Update<Feature>Input) -> Result<<Feature>, <Feature>Error> {
        sqlx::query_as!(
            <Feature>Row,
            r#"UPDATE <feature>s
               SET "name" = COALESCE($2, "name"), "note" = COALESCE($3, "note"), "updated_at" = now()
               WHERE "id" = $1
               RETURNING "id", "user_id", "name", "note", "created_at", "updated_at""#,
            id,
            input.name,
            input.note
        )
        .fetch_one(&self.pool)
        .await
        .map(<Feature>::from)
        .map_err(|e| map_db_error(e, "<feature>: update", Some(<Feature>Error::NotFound), None))
    }

    async fn delete(&self, id: Uuid) -> Result<(), <Feature>Error> {
        let result = sqlx::query!(r#"DELETE FROM <feature>s WHERE "id" = $1"#, id)
            .execute(&self.pool)
            .await
            .map_err(|e| map_db_error(e, "<feature>: delete", None, None))?;
        if result.rows_affected() == 0 {
            return Err(<Feature>Error::NotFound);
        }
        Ok(())
    }
    // find_by_id / create follow the same shape (`Some(NotFound)` on find, `Some(AlreadyExists)` on a unique create)
}
```

**Query rules**

- Queries are inline in `repository.rs`; there is no separate query file.
- Name row structs `<Entity>Row`; fields match the selected columns. Use the `"col!"` / `"col?"`
  aliases only when sqlx cannot infer nullability (`count(*)`, expressions).
- List explicit columns — no `SELECT *`. Quote identifiers (`"user_id"`).
- Lists are offset-paginated (`LIMIT $n OFFSET $m` plus a `count` query); default sort `ORDER BY "created_at" DESC`.
- Always `RETURNING` the full column list on an insert/update that returns the row.
- Partial updates use `COALESCE($n, "col")` with an `Option<T>` parameter so `None` keeps the old value.
- `DELETE`/`UPDATE` without `RETURNING` check `rows_affected() == 0` themselves.
- After any query change: `task core:sqlx-prepare` (needs the dev DB at the latest schema) and commit `core/.sqlx/`. CI's `cargo sqlx prepare --check` fails otherwise.

### Transaction pattern

```rust
async fn create_with_children(&self, input: Input) -> Result<<Feature>, <Feature>Error> {
    with_tx(&self.pool, async |conn: &mut PgConnection| {
        let row = sqlx::query_as!(<Feature>Row, /* INSERT … RETURNING … */)
            .fetch_one(&mut *conn)
            .await
            .map_err(|e| map_db_error(e, "<feature>: create", None, Some(<Feature>Error::AlreadyExists)))?;
        insert_child(conn, row.id, &input).await?;
        Ok(<Feature>::from(row))
    })
    .await
}

async fn insert_child(conn: &mut PgConnection, parent: Uuid, input: &Input) -> Result<(), <Feature>Error> {
    sqlx::query!(/* INSERT … */)
        .execute(conn)
        .await
        .map(|_| ())
        .map_err(|e| map_db_error(e, "<feature>: create child", None, None))
}
```

- `with_tx` commits only when the closure returns `Ok`; an error or drop rolls back.
- Inside the closure use the `&mut PgConnection` it passes (reborrow with `&mut *conn` for all but the last use), **never** the pool, or the query runs outside the transaction.
- The error type only needs `From<DbInternal>`; every feature enum has that impl.
- Invalidate caches and publish events **after** `with_tx` returns.

---

## File: `service.rs`

```rust
#[async_trait]
pub trait Service: Send + Sync {
    async fn list(&self, user_id: Uuid, page: Page) -> Result<<Feature>List, <Feature>Error>;
    async fn get(&self, user_id: Uuid, id: Uuid) -> Result<<Feature>, <Feature>Error>;
    async fn create(&self, user_id: Uuid, input: Create<Feature>Input) -> Result<<Feature>, <Feature>Error>;
    async fn update(&self, user_id: Uuid, id: Uuid, input: Update<Feature>Input) -> Result<<Feature>, <Feature>Error>;
    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<(), <Feature>Error>;
}

pub struct <Feature>Service {
    repo: Arc<dyn Repository>,
}

#[async_trait]
impl Service for <Feature>Service {
    async fn list(&self, user_id: Uuid, page: Page) -> Result<<Feature>List, <Feature>Error> {
        let total = self.repo.count(user_id).await?;
        let items = self.repo.list(user_id, page).await?;
        Ok(<Feature>List { items, total })
    }

    async fn get(&self, user_id: Uuid, id: Uuid) -> Result<<Feature>, <Feature>Error> {
        let item = self.repo.find_by_id(id).await?;
        if item.user_id != user_id {
            return Err(<Feature>Error::NotFound); // ownership → not-found, never forbidden
        }
        Ok(item)
    }

    async fn update(&self, user_id: Uuid, id: Uuid, input: Update<Feature>Input) -> Result<<Feature>, <Feature>Error> {
        self.get(user_id, id).await?;
        self.repo.update(id, input).await
    }
    // create / delete as in the reference feature (delete checks ownership through `get` first)
}
```

**Rules:** a service returns `<Feature>Error` (including repository errors as-is); it can translate one
variant into another when that is a business decision (`UserNotFound` → `InvalidCredentials`).
Context for non-database failures (hashing, token generation) goes into
`<Feature>Error::Internal { op, source }`. A service never logs and returns.

---

## File: `handler.rs`

The pattern is the one in [reference-feature-note.md](reference-feature-note.md#7-handlerrs): an
inner `async fn` per RPC returning `Result<Response<T>, AppError>`, then the generated trait
impl converting once with `.map_err(AppError::into_connect)`.

Extras:

```rust
// pagination
let page = Page::new(req.page, req.per_page, MAX_PAGE_SIZE);
let list = self.svc.list(user_id, page).await?;
Ok(Response::new(<Feature>ListResponse {
    data: list.items.iter().map(to_proto_<feature>).collect(),
    pagination: to_proto_pagination(page, list.total).into(),
    ..Default::default()
}))

// partial update: proto3 `optional` string fields are already Option<String>
self.svc.update(user_id, id, Update<Feature>Input { name: req.name, note: req.note }).await?;

// caller metadata (peer IP, User-Agent) is read in the handler and passed to the service as plain values
let meta = SessionMeta {
    ip_address: ctx.peer_addr().map(|a| a.ip().to_string()),
    user_agent: ctx.header(http::header::USER_AGENT).and_then(|v| v.to_str().ok()).map(str::to_string),
};

// response cookies / headers
Response::new(body).try_with_header(http::header::SET_COOKIE, cookie_string)
```

`validate_payload(&req)?` runs the generated `proto::Validate` impl (from the `@gotags` comments)
and returns `AppError::bad_request()` with one detail per invalid field.

---

## File: `mapper.rs`

```rust
pub fn to_proto_<feature>(item: &<Feature>) -> Proto<Feature> {
    Proto<Feature> {
        id: item.id.to_string(),
        name: item.name.clone(),
        note: item.note.clone(),                                   // proto3 `optional` string → Option<String>
        created_at: Timestamp::from(item.created_at).into(),       // buffa_types::google::protobuf::Timestamp
        updated_at: Timestamp::from(item.updated_at).into(),
        ..Default::default()
    }
}
```

Mappers are pure functions, one per proto message, named `to_proto_<thing>`. Proto types stop at the mapper.

---

## File: `errors.rs`

```rust
#[derive(Debug, Error)]
pub enum <Feature>Error {
    #[error("<feature> not found")]
    NotFound,
    #[error("<feature> already exists")]
    AlreadyExists,
    #[error("{op}: {source}")]
    Internal { op: &'static str, #[source] source: anyhow::Error },
}

impl From<DbInternal> for <Feature>Error { /* Internal { op: e.op, source: e.source.into() } */ }

impl From<<Feature>Error> for AppError {
    fn from(err: <Feature>Error) -> Self {
        let base = match &err {
            <Feature>Error::NotFound => AppError::not_found().with_id("<FEATURE>_NOT_FOUND").with_reason("<feature> not found"),
            <Feature>Error::AlreadyExists => AppError::conflict().with_id("<FEATURE>_ALREADY_EXISTS").with_reason("<feature> already exists"),
            <Feature>Error::Internal { .. } => AppError::internal().with_reason("internal error"),
        };
        base.with_error(err)
    }
}
```

Full pipeline and mapping table: [error-flow.md](error-flow.md).

---

## File: `provider.rs`

```rust
pub struct Deps {
    pub pool: PgPool,
}

pub fn provide(d: Deps) -> <Feature>Handler {
    let repo = Arc::new(PostgresRepository::new(d.pool));
    <Feature>Handler::new(Arc::new(<Feature>Service::new(repo)))
}
```

### When other code needs the service (e.g. an interceptor resolver)

```rust
pub struct Bundle {
    pub handler: <Feature>Handler,
    pub sessions: Arc<dyn SessionResolver>,   // trait declared by the consumer (`helper`)
}

pub fn provide(d: Deps) -> Bundle {
    let svc = Arc::new(<Feature>Service::new(Arc::new(PostgresRepository::new(d.pool))));
    Bundle { handler: <Feature>Handler::new(svc.clone()), sessions: svc }
}
```

The service struct implements the consumer's trait (`impl helper::SessionResolver for AuthService`);
`app` passes `bundle.sessions` on. `Arc<AuthService>` coerces to both `Arc<dyn Service>` and `Arc<dyn SessionResolver>`.

### With cache + events (see cache-event-patterns.md)

`Deps` gains `cache: Option<Arc<Cache>>` and `events: Arc<dyn Publisher>` (a no-op publisher when
the bus is absent); the service takes both and `provide` also returns the listener registration.

---

## File: `access.rs`

```rust
use proto::connect::services::core::v1::{<FEATURE>_SERVICE_<OP>_SPEC /* … */};

pub const ACCESS: AccessPolicy = &[
    (<FEATURE>_SERVICE_<OP>_SPEC.procedure, Access::Public),
];
```

Only list exceptions. The `*_SPEC.procedure` constants come from the generated code, so renaming an
RPC breaks the build instead of silently dropping the policy.

---

## Pagination helper: `helper/page.rs` (create on first use)

```rust
const DEFAULT_PAGE_SIZE: i64 = 20;

/// A 1-based offset page.
#[derive(Debug, Clone, Copy)]
pub struct Page {
    pub number: i64,
    pub size: i64,
}

impl Page {
    #[must_use]
    pub fn new(number: i32, size: i32, max_size: i64) -> Self {
        let size = match i64::from(size) {
            s if s < 1 => DEFAULT_PAGE_SIZE,
            s => s.min(max_size),
        };
        Self { number: i64::from(number).max(1), size }
    }

    #[must_use]
    pub fn offset(self) -> i64 {
        (self.number - 1) * self.size
    }
}
```

Declare `pub mod page;` and re-export `Page` from `helper/mod.rs`. Services and repositories may
take `Page` because `helper` never imports features and carries no transport types.

---

## Tests

None by default; follow the Tests section of AGENTS.md. When one is justified:

- Inline at the bottom of the file: `#[cfg(test)] mod tests { use super::*; … }`; it sees private items.
- Repository tests: `#[cfg(test)]` + `#[cfg(feature = "integration")]` (stacked, so clippy sees test code) with `#[sqlx::test(migrator = "crate::db::MIGRATOR")]`; run with `task core:test:integration` (needs Postgres).
- `all_services_wired` in `app/handler.rs` must keep passing.
- Env-dependent code takes a lookup closure (`Config::from_lookup`) because `std::env::set_var` is `unsafe` in edition 2024.
