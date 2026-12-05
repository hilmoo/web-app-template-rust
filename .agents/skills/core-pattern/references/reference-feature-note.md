# Reference Feature: `note` (plain CRUD)

The smallest complete feature. Read this first; read `features/auth` second (it adds cookies,
sessions, a transaction and a `Bundle` provider on top of the same shape). For the full
scaffold with pagination, partial updates and transactions, see
[feature-module-template.md](feature-module-template.md).

`note` = a user's private notes: create, get, list, delete. Every layer is as small as it can
be while still being the real layer. The snippets are illustrative (there is no `note` feature in
the repo); the APIs they use are the ones `auth` uses.

**Every feature has every layer.** `service.rs` stays even when its methods only forward to the
repository — see [Pass-through service methods](../SKILL.md#pass-through-service-methods-are-intentional).

## Order to write the files

Dependencies point down; write top to bottom and each file compiles against the previous ones.

| # | File | One-line job |
|---|---|---|
| 1 | `openapi/` + regenerate | Contract: RPCs `NoteCreate`, `NoteGet`, `NoteList`, `NoteDelete` |
| 2 | `types.rs` | Domain model + service inputs |
| 3 | `errors.rs` | `NoteError` enum + `From<NoteError> for AppError` |
| 4 | `repository.rs` | `Repository` trait + `PostgresRepository`, inline `query_as!`, `helper::map_db_error` (then `task core:sqlx-prepare`) |
| 5 | `service.rs` | `Service` trait + `NoteService` |
| 6 | `mapper.rs` | domain → proto |
| 7 | `handler.rs` | `NoteHandler` implementing the generated `NoteService` trait |
| 8 | `access.rs` | Only if some procedure is not "authenticated" (omit for `note`) |
| 9 | `provider.rs` | `Deps` + `provide()` |
| 10 | `mod.rs` + `app/handler.rs` | Declare modules; one registration line |
| 11 | tests in `service.rs` | Optional: only when the service has real rules (see AGENTS.md) |

## 2. `types.rs`

```rust
use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Note {
    pub id: Uuid,
    pub user_id: Uuid,
    pub title: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct CreateInput {
    pub title: String,
    pub body: String,
}
```

No `proto`, `connectrpc`, `AppError` or `sqlx` in this file (the boundary script rejects it). IDs
are `Uuid`, nullable columns are `Option<T>`.

## 3. `errors.rs`

```rust
use thiserror::Error;

use crate::helper::{AppError, DbInternal};

#[derive(Debug, Error)]
pub enum NoteError {
    #[error("note not found")]
    NotFound,
    #[error("{op}: {source}")]
    Internal {
        op: &'static str,
        #[source]
        source: anyhow::Error,
    },
}

impl From<DbInternal> for NoteError {
    fn from(e: DbInternal) -> Self {
        Self::Internal { op: e.op, source: e.source.into() }
    }
}

impl From<NoteError> for AppError {
    fn from(err: NoteError) -> Self {
        let base = match &err {
            NoteError::NotFound => AppError::not_found().with_id("NOTE_NOT_FOUND").with_reason("note not found"),
            NoteError::Internal { .. } => AppError::internal().with_reason("internal error"),
        };
        base.with_error(err)
    }
}
```

One variant per outcome the client must tell apart; `Internal` is the fallthrough. The `match`
is exhaustive, so adding a variant forces adding its mapping.

## 4. `repository.rs`

```rust
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::errors::NoteError;
use super::types::{CreateInput, Note};
use crate::helper::map_db_error;

#[async_trait]
pub trait Repository: Send + Sync {
    async fn create(&self, user_id: Uuid, input: CreateInput) -> Result<Note, NoteError>;
    async fn get(&self, user_id: Uuid, id: Uuid) -> Result<Note, NoteError>;
    async fn list(&self, user_id: Uuid) -> Result<Vec<Note>, NoteError>;
    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<(), NoteError>;
}

pub struct PostgresRepository {
    pool: PgPool,
}

impl PostgresRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

struct NoteRow {
    id: Uuid,
    user_id: Uuid,
    title: String,
    body: String,
    created_at: DateTime<Utc>,
}

impl From<NoteRow> for Note {
    fn from(r: NoteRow) -> Self {
        Self { id: r.id, user_id: r.user_id, title: r.title, body: r.body, created_at: r.created_at }
    }
}

#[async_trait]
impl Repository for PostgresRepository {
    async fn create(&self, user_id: Uuid, input: CreateInput) -> Result<Note, NoteError> {
        sqlx::query_as!(
            NoteRow,
            r#"INSERT INTO notes ("user_id", "title", "body") VALUES ($1, $2, $3)
               RETURNING "id", "user_id", "title", "body", "created_at""#,
            user_id,
            input.title,
            input.body
        )
        .fetch_one(&self.pool)
        .await
        .map(Note::from)
        .map_err(|e| map_db_error(e, "note: create", None, None))
    }

    async fn get(&self, user_id: Uuid, id: Uuid) -> Result<Note, NoteError> {
        sqlx::query_as!(
            NoteRow,
            r#"SELECT "id", "user_id", "title", "body", "created_at" FROM notes WHERE "id" = $1 AND "user_id" = $2"#,
            id,
            user_id
        )
        .fetch_one(&self.pool)
        .await
        .map(Note::from)
        .map_err(|e| map_db_error(e, "note: get", Some(NoteError::NotFound), None))
    }

    async fn list(&self, user_id: Uuid) -> Result<Vec<Note>, NoteError> {
        sqlx::query_as!(
            NoteRow,
            r#"SELECT "id", "user_id", "title", "body", "created_at" FROM notes
               WHERE "user_id" = $1 ORDER BY "created_at" DESC"#,
            user_id
        )
        .fetch_all(&self.pool)
        .await
        .map(|rows| rows.into_iter().map(Note::from).collect())
        .map_err(|e| map_db_error(e, "note: list", None, None))
    }

    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<(), NoteError> {
        let result = sqlx::query!(r#"DELETE FROM notes WHERE "id" = $1 AND "user_id" = $2"#, id, user_id)
            .execute(&self.pool)
            .await
            .map_err(|e| map_db_error(e, "note: delete", None, None))?;
        if result.rows_affected() == 0 {
            return Err(NoteError::NotFound);
        }
        Ok(())
    }
}
```

- Ownership lives in the `WHERE`: someone else's note is indistinguishable from a missing one,
  so it surfaces as not-found and never leaks existence.
- Every sqlx error goes through `helper::map_db_error`; the `E` type is inferred from the return type.
- A `DELETE` checks `rows_affected() == 0` itself.
- List explicit columns, quote identifiers, and give row structs the exact column names.
- No `query!` macro compiles until the table exists in the dev DB: run the migration first, then
  `task core:sqlx-prepare` and commit `core/.sqlx/`.

## 5. `service.rs`

```rust
use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;

use super::errors::NoteError;
use super::repository::Repository;
use super::types::{CreateInput, Note};

#[async_trait]
pub trait Service: Send + Sync {
    async fn create(&self, user_id: Uuid, input: CreateInput) -> Result<Note, NoteError>;
    async fn get(&self, user_id: Uuid, id: Uuid) -> Result<Note, NoteError>;
    async fn list(&self, user_id: Uuid) -> Result<Vec<Note>, NoteError>;
    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<(), NoteError>;
}

pub struct NoteService {
    repo: Arc<dyn Repository>,
}

impl NoteService {
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self { repo }
    }
}

#[async_trait]
impl Service for NoteService {
    async fn create(&self, user_id: Uuid, input: CreateInput) -> Result<Note, NoteError> {
        self.repo.create(user_id, input).await
    }

    async fn get(&self, user_id: Uuid, id: Uuid) -> Result<Note, NoteError> {
        self.repo.get(user_id, id).await
    }

    async fn list(&self, user_id: Uuid) -> Result<Vec<Note>, NoteError> {
        self.repo.list(user_id).await
    }

    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<(), NoteError> {
        self.repo.delete(user_id, id).await
    }
}
```

Every method is a pass-through here, and that is correct: the service is where rules go when
they exist (quotas, ownership that SQL cannot express, hashing, orchestration of several repo
calls). Do not delete the layer because a feature has no rules yet.

## 6. `mapper.rs`

```rust
use buffa_types::google::protobuf::Timestamp;
use proto::messages::models::v1::Note as ProtoNote;

use super::types::Note;

pub fn to_proto_note(n: &Note) -> ProtoNote {
    ProtoNote {
        id: n.id.to_string(),
        title: n.title.clone(),
        body: n.body.clone(),
        created_at: Timestamp::from(n.created_at).into(),
        ..Default::default()
    }
}
```

Generated messages carry a hidden unknown-fields member, so build them with `..Default::default()`.
Message-typed fields are `MessageField<T>`: `.into()` an owned value.

## 7. `handler.rs`

```rust
use std::sync::Arc;

use connectrpc::{RequestContext, Response, ServiceRequest, ServiceResult};
use proto::connect::services::core::v1::NoteService as NoteServiceRpc;
use proto::messages::services::core::v1::{
    NoteCreateRequest, NoteCreateResponse, NoteDeleteRequest, NoteDeleteResponse, NoteGetRequest, NoteGetResponse,
    NoteListRequest, NoteListResponse,
};

use super::mapper::to_proto_note;
use super::service::Service;
use super::types::CreateInput;
use crate::helper::{AppError, str_to_uuid, user_id_from_ctx, validate_payload};

pub struct NoteHandler {
    svc: Arc<dyn Service>,
}

impl NoteHandler {
    pub fn new(svc: Arc<dyn Service>) -> Self {
        Self { svc }
    }

    async fn create(&self, ctx: &RequestContext, req: NoteCreateRequest) -> Result<Response<NoteCreateResponse>, AppError> {
        let user_id = user_id_from_ctx(ctx)?;
        validate_payload(&req)?;
        let note = self.svc.create(user_id, CreateInput { title: req.title, body: req.body }).await?;
        Ok(Response::new(NoteCreateResponse { data: to_proto_note(&note).into(), ..Default::default() }))
    }

    async fn get(&self, ctx: &RequestContext, req: NoteGetRequest) -> Result<Response<NoteGetResponse>, AppError> {
        let user_id = user_id_from_ctx(ctx)?;
        let id = str_to_uuid(&req.note_id)?;
        let note = self.svc.get(user_id, id).await?;
        Ok(Response::new(NoteGetResponse { data: to_proto_note(&note).into(), ..Default::default() }))
    }

    async fn list(&self, ctx: &RequestContext) -> Result<Response<NoteListResponse>, AppError> {
        let notes = self.svc.list(user_id_from_ctx(ctx)?).await?;
        Ok(Response::new(NoteListResponse {
            data: notes.iter().map(to_proto_note).collect(),
            ..Default::default()
        }))
    }

    async fn delete(&self, ctx: &RequestContext, req: NoteDeleteRequest) -> Result<Response<NoteDeleteResponse>, AppError> {
        let user_id = user_id_from_ctx(ctx)?;
        self.svc.delete(user_id, str_to_uuid(&req.note_id)?).await?;
        Ok(Response::new(NoteDeleteResponse::default()))
    }
}

#[allow(refining_impl_trait, reason = "handlers return the concrete owned response message")]
impl NoteServiceRpc for NoteHandler {
    async fn note_create(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, NoteCreateRequest>,
    ) -> ServiceResult<NoteCreateResponse> {
        self.create(&ctx, request.to_owned_message()).await.map_err(AppError::into_connect)
    }

    async fn note_get(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, NoteGetRequest>,
    ) -> ServiceResult<NoteGetResponse> {
        self.get(&ctx, request.to_owned_message()).await.map_err(AppError::into_connect)
    }

    async fn note_list(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, NoteListRequest>,
    ) -> ServiceResult<NoteListResponse> {
        self.list(&ctx).await.map_err(AppError::into_connect)
    }

    async fn note_delete(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, NoteDeleteRequest>,
    ) -> ServiceResult<NoteDeleteResponse> {
        self.delete(&ctx, request.to_owned_message()).await.map_err(AppError::into_connect)
    }
}
```

Handler shape, always in this order: user from ctx → syntactic validation / ID parsing →
proto → input → `svc` → domain → proto. The inner `async fn`s return `Result<_, AppError>`; `?`
converts both helper `AppError`s and `NoteError` (through `From`). The trait method converts to
`ConnectError` exactly once with `.map_err(AppError::into_connect)`. The handler never `match`es
on feature errors, never touches the repository or sqlx. The generated trait methods take
`ServiceRequest<'_, T>` (a borrowed view); `.to_owned_message()` gives the owned message.

## 8. `access.rs`

Omitted: the default is "authenticated", which is what every `note` procedure wants. Add the
file only to list public or service-only procedures (see `features/auth/access.rs`).

## 9. `provider.rs`

```rust
use std::sync::Arc;

use sqlx::PgPool;

use super::handler::NoteHandler;
use super::repository::PostgresRepository;
use super::service::NoteService;

pub struct Deps {
    pub pool: PgPool,
}

pub fn provide(d: Deps) -> NoteHandler {
    let repo = Arc::new(PostgresRepository::new(d.pool));
    NoteHandler::new(Arc::new(NoteService::new(repo)))
}
```

`Deps` lists only what this feature needs. Return a `Bundle` (as `auth` does) only when another
part of the app needs the service itself.

## 10. `mod.rs` and wiring

```rust
// features/note/mod.rs
mod errors;
mod handler;
mod mapper;
mod provider;
mod repository;
mod service;
mod types;

pub use provider::{Deps, provide};
```

```rust
// app/handler.rs, in register_connect
let note_handler = note::provide(note::Deps { pool: params.pool.clone() });
let routes = Arc::new(note_handler).register(routes);
service_names.push(NOTE_SERVICE_SERVICE_NAME.to_string());
```

Add `pub mod note;` to `features/mod.rs`. `all_services_wired` fails if the registration line is
forgotten.

## 11. Tests in `service.rs`

Skip this for a pass-through service. Add it only when the service gains real rules, and follow the Tests section of AGENTS.md; put them in an inline `#[cfg(test)] mod tests`. Ownership `WHERE` clauses belong in a repository test (`#[cfg(feature = "integration")]`, `#[sqlx::test]`).

## Checklist before opening a PR

- [ ] Files 2–9 from the table exist (minus `access.rs` if nothing is non-default).
- [ ] `task core:test && task core:lint:check && task core:fmt:check` pass; the boundary script
      rejects layer-boundary violations.
- [ ] `task core:sqlx-prepare` was run and `core/.sqlx/` is committed.
- [ ] No `proto::` in `types.rs`/`service*.rs`/`repository*.rs`; no `sqlx` in `handler*.rs`/`service*.rs`.
