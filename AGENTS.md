# Code style rules

## Layers

Each domain is one crate in `crates/<domain>` with four layers. Omit a layer
that would be empty.

| Layer | Holds | May use |
|---|---|---|
| `domain` | types, errors, constants, pure rules | nothing outside itself |
| `application` | use cases and the port traits they need | `domain` |
| `integration` | HTTP routes and third-party clients | `application`, `domain` |
| `storage` | Postgres, object storage, embedded data | `application`, `domain` |

`integration` and `storage` never use each other. `domain` and `application`
never import `sqlx`, `axum` or `reqwest`. `crates/dev/tests/layers.rs` fails
the build when a boundary is crossed.

`lib.rs` declares the modules and re-exports what other crates need.

## Shared crates

- `core`: database pool and per-user transactions, account identity, HTTP
  helpers, logging.
- `auth`: Clerk session and OAuth verification and the auth middleware.
- `middleware`: rate limits, HTTPS enforcement, security headers, panic
  recovery.
- `server`: the composition root and the binaries. Cross-domain adapters live
  in `crates/server/src/adapters.rs`, so domain crates stay independent.
- `migrate`: applies `db/migrations` and records them in Goose's
  `app.goose_db_version` table.
- `dev`: the developer command.

## Conventions

- No code comments.
- Authentication is applied by the server, per route group. Domain routers
  never add their own.
- Read request bodies with `web::read_body` and an explicit limit.
- Services take dependencies as `Arc<dyn Trait>`. Inject clocks and id
  generators.
- A new route goes into the tables in `crates/server/tests/routes.rs`.

## Database

- Every query that reads or writes user-owned data runs through
  `db::user_tx`. Never query user-owned tables on a raw pool connection.
- Use parameterized SQL only. Never build SQL by concatenating values.
- List columns explicitly. Do not use `SELECT *`.
- Use `NULLIF($n, '')` to turn empty optional strings into `NULL`.
- Provision a missing `app.accounts` row at the start of a user transaction
  (`INSERT ... ON CONFLICT (id) DO NOTHING`) before writing rows that reference
  it.
- Follow `db/migrations/README.md` for every table migration: `app` schema,
  UUID primary key, explicit constraints, indexes, forced row-level security,
  command-specific policies, explicit grants, and no elevated privileges.
- The app and migrator role names are never literals in migration SQL. Write
  `__APP_ROLE__`/`__MIGRATOR_ROLE__`; `migrate` renders every embedded
  migration, substituting the configured `DB_EXPECTED_ROLE`/`DB_EXPECTED_MIGRATOR_ROLE`
  values before applying the SQL. `db/bootstrap/` and `db/test/` SQL
  run through `psql` directly instead, so they take literal role
  names supplied on the `psql` command line, not the placeholders.
- Migrations are append-only. Fix a bad migration with a new migration.
- Fetch a collection with one query (`WHERE id = ANY($1)` or a join), never
  by looping a per-row query over results from an earlier query — that is an
  N+1 query bug.
- Every `List`-style query takes an explicit limit, capped server-side with
  a default and maximum limit pair, so a client can never force an
  unbounded scan by passing a very large or missing limit.
- A business rule that must hold across concurrent requests is enforced by
  a database constraint, not a check-then-write in the server — see
  `app.accounts`'s `clerk_user_id` uniqueness constraint
  (`db/migrations/00002_create_tables.sql`), which stops two concurrent
  signups from ever claiming the same identity. A read in the server, however
  careful, cannot see another transaction's uncommitted write.

## Checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Database tests skip unless `TEST_DATABASE_URL` and its companions are set. CI
sets them with `cargo run -p rt-dev -- test`.

## Shared rules

The hub `AGENTS.md` (`../../AGENTS.md` from this repo root, or https://github.com/Realtalk-RE/realtalk) is the master copy of the shared rules and production warnings. This file carries what Codex and Gemini need when they are opened inside this repo alone.

- Build no UI here; design lives in `../../systems/design`.
- Add no new dependency without a clear need.
- Before calling work done, run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo run -p rt-dev -- test`.
- Update docs in the same change when behavior changes, and delete docs that become wrong.
- Never expose credentials. Keys live in the git-ignored `.env`. Do not read, print, copy or commit it.
- Ask before any destructive action, any production action, and any push.

## Production warnings

Pushing main in apps/web or apps/server deploys to production. Railway builds and ships every push to main automatically, and nothing stages it first. Check lint, tests and git status, commit only the files for the task, and get the owner's yes before pushing.

The local .env in apps/server points at the production database through an SSH tunnel (last confirmed by the owner in November 2026; nobody may open it to re-check), so writes, migrations and authenticated API tests run from a laptop hit production. Treat cargo run -p rt-dev -- migrate and cargo run -p rt-dev -- run as production changes unless the owner has confirmed otherwise. cargo run -p rt-dev -- test is safe: it ignores .env and uses a disposable container.
