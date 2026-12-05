# Response Shape

Responses are protobuf messages generated from `openapi/` → `proto/`. There is no JSON
envelope written by hand: Connect serializes the message (JSON or binary) and errors.

## Success

Every response message wraps its payload in `data`:

```protobuf
message ThingGetResponse {
  models.v1.Thing data = 1;
}
```

```rust
Ok(Response::new(ThingGetResponse {
    data: to_proto_thing(&item).into(),
    ..Default::default()
}))
```

| Operation | Response |
|---|---|
| Get / Create / Update | `{ data: <Model> }` |
| List | `{ data: [<Model>], pagination: { total, page, per_page } }` |
| Delete / Logout / fire-and-forget | empty message `{}` |

Create returns the created entity (Connect has no 201 — success is success).

## Pagination

List requests carry `page` (1-based) and `per_page`; the handler clamps them with
`Page::new(req.page, req.per_page, MAX_PAGE_SIZE)` (see feature-module-template.md), and the
response includes a shared `models.v1.Pagination` (define it once in `openapi/` as a common schema).

```rust
Ok(Response::new(ThingListResponse {
    data: list.items.iter().map(to_proto_thing).collect(),
    pagination: to_proto_pagination(page, list.total).into(),
    ..Default::default()
}))
```

## Errors

`AppError::into_connect()` produces a Connect error:

```json
{
  "code": "not_found",
  "message": "The requested resource could not be found",
  "details": [
    { "type": "google.rpc.ErrorInfo", "value": "…", "debug": { "reason": "thing not found" } }
  ]
}
```

| Part | Source |
|---|---|
| `code` | the `AppError` kind (`not_found()` → `not_found`; `conflict()` → `failed_precondition`) |
| `message` | fixed text per kind ("The requested resource could not be found", …) |
| `ErrorInfo.reason` | `with_reason(…)` — the user-safe message the frontend shows |
| `BadRequest.field_violations` | `with_detail(field, description)` — filled by `validate_payload` for invalid fields |
| (log only) | `with_id`, `with_debug` / `with_error` cause chain — logged by `ConnectLogger`, never sent |

Each detail carries `type`, the protobuf `value` (base64) **and** a `debug` JSON object. The
frontend (`shared/lib/errors.ts`) reads `debug.reason` and `debug.fieldViolations`, so keep
emitting `debug`. connect-rust only builds details from buffa messages and `google.rpc.*` is not in
the registry, so `helper/error.rs` encodes the two detail messages by hand and sets `debug` itself.

## Handler Decision Tree

```
Caller/ID/payload problem (user_id_from_ctx, str_to_uuid, validate_payload)?
  ├─ YES → `?` (already an AppError)
  └─ NO  → service returned an error?
           ├─ YES → `?` (From<FeatureError> for AppError)
           └─ NO  → Ok(Response::new(…Response { data: to_proto_…(&x).into(), ..Default::default() }))
then, once, in the trait method: .map_err(AppError::into_connect)
```

## Rules

- Never hand-build response JSON or `ConnectError` in features.
- Never put internal error text in `with_reason`; use `with_error` / `with_debug`.
- Proto field names come from the OpenAPI schema — change the contract in `openapi/`, regenerate, never edit `proto/gen/rust`.
