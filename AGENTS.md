# Code style rules

## Layers

Each domain is one crate in `crates/<domain>` with four layers. Omit a layer
that would be empty.

| Layer | Holds |
|---|---|
| `domain` | types, errors, constants, pure rules |
| `application` | use cases and the port traits they need |
| `integration` | HTTP routes and third-party clients |
| `storage` | Postgres, object storage, embedded data |

`crates/dev/tests/layers.rs` lists what each layer may not import and fails
when a boundary is crossed.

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

- Authentication is applied by the server, per route group. Domain routers
  never add their own.
- Read request bodies with `web::read_body` and an explicit limit.
- Services take dependencies as `Arc<dyn Trait>`. Inject clocks and id
  generators.
- A new route goes into the tables in `crates/server/tests/routes.rs`. The
  test checks the routes it lists; it does not notice a path left out.

## Database

- Every query that reads or writes user-owned data runs through
  `db::user_tx`. Never query user-owned tables on a raw pool connection.
- Use parameterized SQL only. Never build SQL by concatenating values.
- Use `NULLIF($n, '')` to turn empty optional strings into `NULL`.
- Provision a missing `app.accounts` row at the start of a user transaction
  (`INSERT ... ON CONFLICT (id) DO NOTHING`) before writing rows that reference
  it.
- A table migration gives every column explicit `NOT NULL`, foreign-key,
  unique and check constraints, indexes its foreign keys and expected
  filters, writes one policy per command with both `USING` and `WITH CHECK`
  on updates, and grants only the operations the API needs. Forced row-level
  security, an app-role policy on every table, write policies pinned to
  `app.current_user_id()` and the ban on elevated grants are checked by
  `crates/core/tests/security.rs` and `crates/core/tests/schema.rs`.
- Write `__APP_ROLE__`/`__MIGRATOR_ROLE__` in migration SQL; `migrate`
  substitutes `DB_EXPECTED_ROLE`/`DB_EXPECTED_MIGRATOR_ROLE` before applying
  it. `db/bootstrap/` and `db/test/` run through `psql` and use literal role
  names.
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

## Developer command

The repository has one developer command:

```sh
cargo run -p rt-dev -- setup
cargo run -p rt-dev -- migrate
cargo run -p rt-dev -- migration-status
cargo run -p rt-dev -- test
cargo run -p rt-dev -- run
cargo run -p rt-dev -- mock
```

`setup` creates an ignored `.env` from `.env.example` only when `.env` does
not already exist. It never overwrites credentials. The binaries do not load
`.env` themselves; the developer command exports it before running the API or
migrations.

Other binaries:

```sh
cargo run -p rt-server --bin articles-worker -- --dry-run
cargo run -p rt-server --bin article-digest
cargo run -p rt-server --bin creators-worker -- --dry-run
cargo run -p rt-server --bin listing-photos-backfill
cargo run -p rt-market --bin schoolsdata
```

`test` needs Docker. It creates a disposable PostgreSQL container, bootstraps the
roles, applies every migration, runs every test and removes the container. It
never reads `.env`: it overrides every database URL with a loopback one, so a
production URL in your shell or `.env` cannot be used by tests.

## Mock articles on localhost

`cargo run -p rt-dev -- mock` runs the API on port 8090 with made-up articles
from `db/mock/articles.sql` and sample creator posts from
`db/mock/creators.sql`. It needs Apple's `container` tool. It starts a
disposable PostgreSQL container on `127.0.0.1:55433`, applies every migration,
loads the articles and starts the server. Stopping it deletes the container.

`YOUTUBE_API_KEY` is the only value it takes from `.env`, so podcasts load;
without it they are empty. It passes on nothing else from `.env` and none of
your shell's credentials, so it cannot reach the production database. The
Clerk, Stripe and Resend keys are placeholders: reading articles works,
signing in does not.
The port differs from `run` (8080), so both can be up at once. To see the
articles on the web site, start the hub's `web-mock` preview
(`.claude/launch.json`) and open http://localhost:5200. Plain `pnpm dev` still
forwards `/api` to port 8080.

## Creator posts in the feed

`crates/creators` gathers posts from the investors and shows whose approach
matches David's. `GET /api/v1/feed/creators` returns the newest ones, at most
four per creator.

`crates/creators/data/creators.json` is the directory. Each creator has a
`why` and their accounts. Set `broad` when much of what they post is off
topic. Only posts whose title is about property or saving money are then kept;
X, Instagram and Bluesky posts always have to be. Leave out anyone whose main
job is selling a course, a service or an investment. Removing a creator from the
file hides their posts as soon as the API is deployed.

`screen` in `crates/creators/src/domain/rules.rs` keeps sales out. A post is
dropped when its title pitches something (a course, a discount, "link in bio",
easy money, crypto) or it is a paid ad. A good title with a sales blurb under it
stays, without the blurb.

`GET /api/v1/feed/concepts` returns the book ideas in
`crates/creators/data/concepts.json`. Write each one in our own words, in at most
300 characters, and name the book and author. Never paste a passage from the
book. `link` may only point to a page on our site.

| Platform | `handle` | How posts are read | Needs |
|---|---|---|---|
| `youtube` | @name without the @, or the `UC...` channel ID | YouTube Data API | `YOUTUBE_API_KEY` |
| `podcast` | Apple Podcasts show ID | Apple lookup, then the show's RSS feed | nothing |
| `blog` | site host | the RSS or Atom URL in `feed`; skipped when empty | nothing |
| `x` | username | X recent search, up to 100 posts per query | `X_BEARER_TOKEN` |
| `instagram` | username | Instagram Business Discovery (business and creator accounts only) | `INSTAGRAM_ACCESS_TOKEN`, `INSTAGRAM_BUSINESS_ID` |
| `bluesky` | handle | public Bluesky API | nothing |
| `tiktok`, `threads`, `facebook`, `linkedin`, `reddit` | username | not read; kept as a record | |

The last group has no reader here: those platforms do not offer a general,
self-serve way for a business to republish other people's posts, and this
server does not scrape.

`creators-worker` does the gathering (see `RAILWAY.md`). It stores a short
excerpt, a picture link and a link to the original, never the full post. Each
run replaces an account's posts with what the platform returns now, so a post
its author deletes goes away on the next run. Posts are kept for 30 days, or 7
on X. An account that fails keeps its earlier posts.

## Reminder emails

Members set reminders on their Watchlist. `crates/notifications` keeps them in
`app.reminders` and serves `GET /api/v1/reminders` and
`PUT`/`DELETE /api/v1/reminders/{id}`, up to 200 a member. Finishing a reminder
deletes it. Moving one to a new time clears its email state, so it can email
again.

The API process looks for due reminders once a minute. It claims each one with
a single `UPDATE` before sending, so two API replicas never send the same one.
A failed send is tried again after 10 minutes, up to five times, and a reminder
more than 24 hours late is never emailed. Members turn the emails off with
`reminder_emails` in `/api/v1/me/notification-preferences`; it starts on.

## Article voice

The articles worker rewrites each feed item with Claude (the Anthropic API,
`ANTHROPIC_API_KEY`, plus `ANTHROPIC_WORKSPACE_ID` when the key isn't scoped
to one workspace, and optional `ANTHROPIC_MODEL`). It writes in David's
voice: `crates/articles/data/david_voice.txt` holds his style guide and verbatim
passages from his book, embedded at build time and sent as a cached system
prompt. The per-item rules in the rewrite prompt keep him out of the copy
(byline stays "RealTalk Staff", no "I", no invented numbers). To tune the
voice, edit `david_voice.txt` directly.

Every ingested article ends with a "Sources" section citing the original
outlet, headline, date and link (`crates/articles`). It is part
of the stored body, so editors see it and can adjust it like any paragraph.

## Checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Database tests skip unless `TEST_DATABASE_URL` and its companions are set. CI
sets them with `cargo run -p rt-dev -- test`. `crates/dev/tests/repository.rs`
fails on any comment in a tracked Rust, SQL, shell, TOML, YAML, Dockerfile,
`.env.example` or ignore file,
on a literal role name in a migration and on `SELECT *` outside tests.

The hub `AGENTS.md` (`../../AGENTS.md` from this repo root, or https://github.com/Realtalk-RE/realtalk) is the master copy of the shared engineering rules and production warnings.

## Branch rule

`jason/edits` is the owner's playground, and work from every cloud session goes there. Start from the latest `origin/jason/edits`, not `main`. If a session has to use its own `claude/*` branch, open its pull request into `jason/edits`. Never push, merge or open a pull request into `main` unless the owner asks for it in that session, because `main` deploys to production.

## Production warnings

Pushing main in apps/web or apps/server deploys to production. Railway builds and ships every push to main automatically, and nothing stages it first. Check lint, tests and git status, commit only the files for the task, and get the owner's yes before pushing.

The local .env in apps/server points at the production database through an SSH tunnel (last confirmed by the owner in November 2026; nobody may open it to re-check), so writes, migrations and authenticated API tests run from a laptop hit production. Treat cargo run -p rt-dev -- migrate and cargo run -p rt-dev -- run as production changes unless the owner has confirmed otherwise. cargo run -p rt-dev -- test is safe: it ignores .env and uses a disposable container.
