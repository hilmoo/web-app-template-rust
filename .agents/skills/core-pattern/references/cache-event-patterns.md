# Cache-Aside & Event Bus Patterns with NATS (future)

Neither `core/src/cache` nor `core/src/event` exists yet. When a feature first needs
caching or pub/sub, create the module with the API below and follow these patterns —
don't invent a different shape. Both are **optional** dependencies: every feature must
keep working when they are absent.

Both modules sit on a single shared NATS client created in `app`:

- **Cache** → JetStream **Key-Value** store (`async_nats::jetstream::kv::Store`).
- **Events** → NATS **subjects** (core NATS for fire-and-forget, JetStream for acked publish).

Library: `async-nats` (use its `jetstream` module). Boundary rules apply: `cache` and `event`
are infra like `helper`, so they never import a feature, and services depend on narrow traits
(`Arc<dyn Cache>`-style or the concrete `Cache` wrapper), never on `async_nats` types.

## Cache Layer (`cache/`)

Typed, generic KV operations with `serde_json` serialization and in-flight deduplication.

### NATS KV constraints (read first)

- **Keys may not contain `:`.** Allowed characters are `A-Za-z0-9`, `-`, `_`, `/`, `=`, `.`.
  Use `.` as the separator: `thing.<uuid>`, never `thing:<uuid>`.
- **Namespace = bucket.** Use one bucket per app (`webapp`); feature prefixes stay in the key.
- **No native batch operations.** Batch reads are concurrent `get`s (bounded with
  `futures::stream::StreamExt::buffer_unordered(16)`); batch writes are concurrent `put`s.
- **TTL** is set on the bucket (`kv::Config { max_age, .. }`) as the default. Per-key TTL needs a
  bucket created with `limit_markers`.
- A miss is `None` from `store.get(key)`; the cache module returns `Ok(None)` and never an error for it.

### API

```rust
let store = cache::open_bucket(&js, BucketConfig {
    name: "webapp",
    max_age: Duration::from_secs(3600),      // default TTL for the bucket
    history: 1,
    storage: StorageType::Memory,            // or File
}).await?;                                   // create-or-update: startup is idempotent

let cache = Cache::new(store);

cache.set("user.<id>", &user, Some(Duration::from_secs(3600))).await?; // None → bucket default
let user: Option<User> = cache.get("user.<id>").await?;                // Ok(None) on miss
cache.delete("user.<id>").await?;                                      // idempotent invalidate
cache.forget("user.<id>");                                             // drop the in-flight entry
```

### Cache-aside: fetch one

```rust
const CACHE_KEY_PREFIX: &str = "thing.";
const CACHE_TTL: Duration = Duration::from_secs(15 * 60);

fn cache_key(id: Uuid) -> String {
    format!("{CACHE_KEY_PREFIX}{id}")
}

async fn get(&self, user_id: Uuid, id: Uuid) -> Result<Thing, ThingError> {
    let item = self.find(id).await?;
    if item.user_id != user_id {
        return Err(ThingError::NotFound);
    }
    Ok(item)
}

async fn find(&self, id: Uuid) -> Result<Thing, ThingError> {
    let Some(cache) = &self.cache else {
        return self.repo.find_by_id(id).await;
    };
    cache
        .fetch_one(&cache_key(id), CACHE_TTL, || self.repo.find_by_id(id))
        .await
}
```

Flow: `store.get` → miss → deduplicated fetcher → `store.put` → return. Ownership checks run
**after** the cache, on the domain value — never cache per-user "allowed" results.

### Cache-aside: fetch many

`cache.fetch_many(ids, key_fn, id_fn, group_key, fetcher, ttl)` builds the keys, runs bounded
concurrent `get`s, collects the misses, fetches them in one repository call, writes them back
concurrently and merges. For very large id lists skip the cache and go straight to the database
rather than fanning out hundreds of KV round-trips.

### Invalidation on write

```rust
async fn update(&self, user_id: Uuid, id: Uuid, input: UpdateThingInput) -> Result<Thing, ThingError> {
    self.get(user_id, id).await?;
    let item = self.repo.update(id, input).await?;
    self.invalidate(id).await;
    Ok(item)
}

async fn invalidate(&self, id: Uuid) {
    let Some(cache) = &self.cache else { return };
    if let Err(err) = cache.delete(&cache_key(id)).await {
        tracing::warn!(key = cache_key(id), error = %err, "cache delete failed");
    }
    cache.forget(&cache_key(id));
}
```

`delete` writes a delete marker, not a purge; with `history: 1` the old value is not readable
afterwards. Purge only if you need to drop history.

**Rules:**

- Always `delete` + `forget` on create/update/delete affecting a cached key.
- Invalidate **after** the write succeeds (after `with_tx` returns when in a transaction).
- Cache failures are best-effort: `tracing::warn!` and continue — never fail the request.
- Cache domain types only (never proto, never sqlx rows); they derive `Serialize`/`Deserialize`.
- Keys use `.` separators only (no `:`).
- `Deps.cache` may be `None` → database-only path.
- Multi-instance note: KV is shared across instances, so invalidation is global. In-flight
  deduplication only covers one instance — that is fine.

---

## Event Bus (`event/`)

Pub/sub for side effects and cross-feature reactions, backed by the NATS server already used
for the cache. Events are **serialized (JSON)** and can reach subscribers in other instances.

### Delivery semantics

| Method | Transport | Guarantee | Use for |
|---|---|---|---|
| `publish_async` | core NATS `client.publish` | at-most-once, non-blocking | default side effects (logs, stats, cache warm) |
| `publish` | JetStream `publish` (waits for ack) | persisted, at-least-once | events that must not be lost |

JetStream publishing requires a stream covering the subject space. `Bus::new` creates/updates one
stream (default name `EVENTS`, subjects `events.>`). Handlers for JetStream events may see
duplicates — make them idempotent (`Event::id` is sent as the `Nats-Msg-Id` header, so the server
also dedupes within the stream's duplicate window).

### Types

```rust
/// What services depend on (not the concrete `Bus`).
#[async_trait]
pub trait Publisher: Send + Sync {
    async fn publish(&self, event: Event) -> anyhow::Result<()>;        // durable: waits for the ack
    async fn publish_async(&self, event: Event) -> anyhow::Result<()>;  // fire-and-forget
}

pub struct NoopPublisher; // discards everything; used when NATS is absent

pub struct Event {
    pub id: String,       // generated UUID
    pub topic: String,
    pub payload: serde_json::Value,
}

impl Event {
    pub fn new(topic: &str, payload: &impl Serialize) -> anyhow::Result<Self>;
    pub fn payload_as<T: DeserializeOwned>(&self) -> anyhow::Result<T>;
}

impl Bus {
    pub async fn new(client: async_nats::Client) -> anyhow::Result<Self>;
    pub async fn subscribe<F, Fut>(&self, topic: &str, subscriber_id: &str, handler: F) -> anyhow::Result<()>
    where F: Fn(Event) -> Fut + Send + Sync + 'static, Fut: Future<Output = anyhow::Result<()>> + Send;
    pub async fn close(&self) -> anyhow::Result<()>; // stop subscriptions, finish in-flight handlers
}
```

Wire format: subject `events.<topic>`, headers `Nats-Msg-Id` (= `Event::id`) and `Event-Topic`,
body is the JSON payload.

### Topics (`<feature>/events.rs`)

```rust
pub const TOPIC_THING_CREATED: &str = "thing.created";
pub const TOPIC_THING_UPDATED: &str = "thing.updated";
pub const TOPIC_THING_DELETED: &str = "thing.deleted";
```

Format `<feature>.<action>`, lowercase, dot-separated (dots are NATS subject tokens, so
`events.thing.*` and `events.>` wildcards work). Only declare topics the feature actually
publishes. Never put `*`, `>`, spaces, or `:` in a topic.

### Publishing (service)

```rust
async fn create(&self, user_id: Uuid, input: CreateThingInput) -> Result<Thing, ThingError> {
    let item = self.repo.create(user_id, input).await?;
    self.publish(TOPIC_THING_CREATED, &item).await;
    Ok(item)
}

async fn publish(&self, topic: &str, payload: &impl Serialize) {
    let result = match Event::new(topic, payload) {
        Ok(event) => self.events.publish_async(event).await,
        Err(err) => Err(err),
    };
    if let Err(err) = result {
        tracing::warn!(topic, error = %err, "publish event failed");
    }
}
```

**Rules:**

- `publish_async` by default — handlers must not block the RPC. Use `publish` only when the event must survive a subscriber or server restart.
- Publish **after** the write (after `with_tx` returns), never inside the transaction closure.
- Publish failure is a warning, not an error.
- The payload is the domain value (or its id for deletes) — never proto. It must be serializable, and its JSON shape is now a **cross-instance contract**: add fields, don't rename or remove them.

### Subscribing (`<feature>/listeners.rs`)

```rust
pub async fn register_listeners(bus: Option<&Bus>) -> anyhow::Result<()> {
    let Some(bus) = bus else { return Ok(()) };
    bus.subscribe(TOPIC_THING_CREATED, "thing.on-created", |event| async move {
        let created: Thing = event.payload_as()?;
        tracing::info!(id = %created.id, "thing created");
        Ok(())
    })
    .await
}
```

- Handle the absent bus (`None`).
- Subscriber ID `<feature>.<handler-name>`. It is used as the **NATS queue group**, so when the app
  runs N instances, exactly one instance handles each event per subscriber ID. Two different
  subscriber IDs on the same topic each receive every event.
- For JetStream-published events, the subscriber ID is also the **durable consumer name** (dots
  replaced with `-`), so the handler resumes after restarts.
- Return errors (the bus logs them; JetStream events are nak'ed with backoff, core events are dropped); handlers run in their own task so a panic cannot take the bus down.

### Wiring

The service gets an `Arc<dyn Publisher>` (`NoopPublisher` when there is no bus); listeners get the
`Bus`. See the "With cache + events" `provide()` in feature-module-template.md.

Cross-feature subscriptions (A publishes, B reacts) are registered in `app`, not inside either
feature, so neither imports the other:

```rust
// app/…
event_bus
    .subscribe(thing::TOPIC_THING_CREATED, "stats.on-thing-created", move |event| {
        let stats = stats.clone();
        async move {
            let created: ThingCreated = event.payload_as()?;   // local struct with only the fields needed
            stats.track_creation(created.id).await?;
            Ok(())
        }
    })
    .await?;
```

Because payloads cross a serialization boundary, the subscriber decodes into its own view of the
type; for loose coupling, define a small local struct with only the fields it needs instead of
importing the publisher's domain type.

### Lifecycle (`app/deps.rs`)

```rust
let client = async_nats::ConnectOptions::new()
    .name("webapp")
    .retry_on_initial_connect()
    .connect(&cfg.nats_url)
    .await;
// NATS is optional: on error log a warning, leave cache None and use NoopPublisher, and continue.

let js = async_nats::jetstream::new(client.clone());
let cache = Cache::new(cache::open_bucket(&js, cache_cfg).await?);
let bus = Bus::new(client.clone()).await?;

// cleanup, in this order:
bus.close().await?;      // FIRST: drain subscriptions/async handlers while NATS and the database are still open
client.drain().await?;   // flush pending publishes, then close the connection
pool.close().await;
```

If connecting fails or `nats_url` is empty, pass `None` for the cache and `NoopPublisher` for the
publisher — features must keep working.
