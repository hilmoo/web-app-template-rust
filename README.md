# web-app-template

Full-stack template: **Rust** (ConnectRPC + sqlx) backend, **React** frontend (TanStack Query + Router), **Postgres**.
Ships with email/password auth (register, login, sessions, edit profile) and nothing else.

## Project map

```
core/         Rust server: ConnectRPC handlers, inline sqlx queries, embeds the built SPA
frontend/     Vite + React + Mantine, connect-query, TanStack Router
migration/    Drizzle schema: source of truth for tables
openapi/      TypeSpec API definitions (openapi.json is generated)
proto/        Generated .proto registry + Rust crate / TypeScript package, plus tools/gen-validate
scripts/      rename.sh (one-off placeholder rename), install-codegen-tools.sh, kill-orphans.sh
```

Where things live:

| Path                             | Purpose                                      |
| -------------------------------- | -------------------------------------------- |
| `migration/src/schema/<name>.ts` | One Drizzle table file per feature           |
| `openapi/src/<name>/`            | TypeSpec API per feature (`main.tsp`, ...)   |
| `openapi/src/main.tsp`           | Imports every feature's API                  |
| `core/src/features/<name>/`      | Handlers, services, repositories per feature |
| `core/src/app/handler.rs`        | Registers feature handlers                   |
| `core/src/config.rs`             | Env config                                   |
| `frontend/src/features/<name>/`  | API hooks, components, pages per feature     |
| `frontend/src/routes/`           | File-based routes                            |

Root tooling: `Cargo.toml` (Rust workspace), `Taskfile.yml` (run `task --list`; each package has its own Taskfile), `devbox.jsonc` (pinned toolchain), `.devcontainer/`, `protoforge.yaml` (generation pipeline), `.lefthook.yml` (git hooks), `.github/workflows/ci.yml`, `Dockerfile`, `zellij-dev.kdl` (layout for `task dev`), `renovate.json`.

## Code generation

One pipeline, driven by [protoforge](https://github.com/hilmoo/protoforge):

```
Drizzle schema → SQL migrations + TypeSpec → openapi.json → .proto → Rust / TS clients
```

Generated files are committed and marked `linguist-generated`. Edit the **source**, never the output. Exception: `openapi/src/_generated/db.augmented.tsp` is hand-written (formats and visibility layered on the generated `db.tsp`).

| Source                                         | Generated                                                                                               |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `migration/src/schema`                         | `migration/drizzle`, `core/src/db/migrations`, `migration/schema.dbml`, `openapi/src/_generated/db.tsp` |
| `openapi/src`                                  | `openapi/openapi.json`, `proto/registry`, `proto/gen` (Rust and TypeScript)                             |
| queries in `core/src/features/*/repository.rs` | `core/.sqlx` (offline query data)                                                                       |
| `openapi/openapi.json`                         | `frontend/src/api/schemas` (zod, via orval)                                                             |
| `frontend/src/routes`                          | `frontend/src/routeTree.gen.ts`                                                                         |

| Command                  | Does                                                                                         |
| ------------------------ | -------------------------------------------------------------------------------------------- |
| `task gen:all`           | `gen:sql` then `gen:api` (needs Postgres up, since Drizzle `push` runs)                      |
| `task gen:sql`           | Drizzle → SQL migrations (pushed to the dev DB, synced into core), then `core:sqlx-prepare`  |
| `task gen:api`           | TypeSpec → OpenAPI → proto → buf + `gen-validate` (also builds the TS proto package) → orval |
| `task gen:preview`       | Drizzle → DBML + OpenAPI only; never touches the database                                    |
| `task gen:verify`        | Regenerate `openapi` and `proto` and fail on drift                                           |
| `task core:sqlx-prepare` | Refresh `core/.sqlx` after editing a query (needs the dev DB at the latest schema)           |
| `task proto`             | buf generate (Rust + TS), descriptor set, validation impls                                   |

`gen:*` tasks come from the remote protoforge Taskfile; `task gen:plan` dry-runs and `task gen:doctor` checks required tools.

## Getting started

1. Scaffold (the script prompts for the project name, replaces the `web-app-template` placeholder everywhere, and sets up `.devcontainer/.env`). Use plain git rather than `degit`, which does not preserve the `.claude/skills` symlinks:
   ```bash
   git clone --depth 1 https://github.com/hilmoo/web-app-template my-new-app
   cd my-new-app
   rm -rf .git && git init
   scripts/init.sh   # prompts for the project name and devcontainer nix setup, then deletes itself
   git add -A && git commit -m "init"
   ```
   Alternatively, with the GitHub CLI (creates your own repo from the template):
   ```bash
   gh repo create my-new-app --template hilmoo/web-app-template --private --clone
   cd my-new-app
   scripts/init.sh
   git add -A && git commit -m "init"
   ```
2. Open in the devcontainer (installs devbox, cargo and pnpm deps, git hooks, protoforge, and the Rust codegen plugins, and creates `.env`). Without it: `devbox shell`, `pnpm install`, `cp .env.example .env`.
3. `task proto:build-typescript` once, so the frontend can import the TS proto package (`task gen:all` does this too).
4. `task migration:push` creates the schema in the dev database (`task gen:sql` pushes too). `task core:migrate-*` is for production databases only.
5. `task dev` starts core (`:8080`, serves `/api` and proxies Vite) and frontend (`:3000`) in zellij.

Open <http://localhost:8080> and register an account.

## Adding a feature

Use `auth` as the reference (`core/src/features/auth`, `frontend/src/features/auth`).

1. Add a table: `migration/src/schema/<name>.ts`.
2. Add `openapi/src/<name>/` (copy the shape of `openapi/src/auth/`) and import it in `openapi/src/main.tsp`.
3. `task gen:all`, write the queries inline in `core/src/features/<name>/repository.rs` (`sqlx::query_as!`), then `task core:sqlx-prepare`.
4. Implement `core/src/features/<name>` and register it in `core/src/app/handler.rs`.
5. Add `frontend/src/features/<name>` hooks (`useQuery` / `useMutation`) and a route in `frontend/src/routes`.

Procedures require authentication by default. Opt out per procedure with an `ACCESS` policy (see `core/src/features/auth/access.rs`).

## Configuration

Set in `.env` (git-ignored; see `.env.example`):

| Variable                   | Notes                                                                                                                                      |
| -------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| `DATABASE_URL`             | Postgres connection string (required)                                                                                                      |
| `SECRET`                   | Hashes session tokens (required)                                                                                                           |
| `SERVICE_SECRET`           | Bearer token for trusted internal services (required)                                                                                      |
| `APP_ENV`                  | `production` enables secure cookies, and requires `SECRET` and `SERVICE_SECRET` to be distinct, 32+ chars, and not the example placeholder |
| `LISTEN_ADDR`, `LOG_LEVEL` | Optional. Defaults: `127.0.0.1:8080`, `INFO`                                                                                               |

## Tests and checks

Run per package: `task core:<x>`, `task frontend:<x>` and `task migration:<x>`.

| Task                      | core | frontend | migration |
| ------------------------- | :--: | :------: | :-------: |
| `test`                    | yes  |   yes    |           |
| `lint` / `lint:check`     | yes  |   yes    |    yes    |
| `fmt` / `fmt:check`       | yes  |   yes    |    yes    |
| `compile` (`cargo check`) | yes  |          |           |
| `build`                   | yes  |   yes    |           |

Root shortcuts: `task lint`, `task build`. Frontend typecheck: `pnpm --filter frontend typecheck`.

- Rust tests sit next to the code (`*_test.rs`). Tests needing Postgres are behind the `integration` Cargo feature and use `#[sqlx::test]`; run with `task core:test:integration`.
- `core:lint` runs clippy plus `core/scripts/check-boundaries.sh`, which enforces the handler → service → repository import boundaries.
- Frontend tests are `src/**/*.test.ts`.
- CI (`.github/workflows/ci.yml`) runs `cargo fmt`, clippy, the boundary check, tests, `cargo sqlx prepare --check` against Postgres, typecheck and builds.
- [lefthook](https://github.com/evilmartians/lefthook) pre-commit checks formatting and boundaries of staged Rust files and lints and format-checks staged TypeScript files. Skip once with `--no-verify`.

## Production

```bash
docker build -t my-new-app .
docker run --env-file .env -e APP_ENV=production -p 8080:8080 my-new-app
```

The image (a glibc binary on `distroless/cc`) embeds the built frontend, runs as non-root, and has a healthcheck (`/app/main healthcheck`). It needs an external Postgres. Apply migrations with `/app/main migrate up` (or `task core:migrate-up` with `DATABASE_URL` pointing at the production database).

## Editor

The devcontainer uses [rust-analyzer](https://rust-analyzer.github.io/) (`rust-lang.rust-analyzer`) as the Rust language server with clippy as the on-save check and as the formatter (format on save). Machine-specific rust-analyzer tuning (threads, separate target dir) lives in `.vscode/settings.json`.

Nothing else in the repository depends on the language server.
