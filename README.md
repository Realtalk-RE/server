# RealTalk Server

Rust API for RealTalk.

See `RAILWAY.md` for how this deploys: a one-shot migrate service plus a
horizontally scaled api service, split so the api service never holds
migration credentials.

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
cargo run -p rt-server --bin listing-photos-backfill
cargo run -p rt-market --bin schoolsdata
```

## Mock articles on localhost

`cargo run -p rt-dev -- mock` runs the API on port 8090 with made-up articles
from `db/mock/articles.sql`. It needs Apple's `container` tool. It starts a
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

## One-command tests

With Docker running, execute:

```sh
cargo run -p rt-dev -- test
```

The command calls `docker compose`, so it fails on a machine without Docker.

This command creates a disposable PostgreSQL container, bootstraps the local
database roles, applies every migration, and runs every test. It then removes
the container and its data, including after a failed test. CI runs the same
command.

The test command never reads `.env`. It hard-overrides `DATABASE_URL`,
`MIGRATION_DATABASE_URL` and the `TEST_*` URLs with loopback-only URLs for the
container, so a Railway or production URL in your shell or `.env` cannot be
used by tests. Without those variables, `cargo test --workspace` skips the
database tests.

## Database roles

- The app role (`DB_EXPECTED_ROLE`, `realtalk_app` by default) is the API
  runtime role. It cannot create schemas or tables, own objects, change RLS,
  truncate tables, or assume the migration role.
- The migrator role (`DB_EXPECTED_MIGRATOR_ROLE`, `realtalk_migrator` by
  default) owns the `app` schema and applies reviewed schema migrations. The
  migration command refuses any other database role.

The API verifies `current_user` at startup and refuses to start unless it is
connected as the configured app role.

Both role names are environment variables, not literals baked into the
database: `db/bootstrap/001_roles_and_schema.sql` creates whatever roles the
administrator names when running it, and the `migrate` binary renders every
embedded migration with
`DB_EXPECTED_ROLE`/`DB_EXPECTED_MIGRATOR_ROLE` substituted in before
applying it, since `GRANT ... TO` and `CREATE POLICY ... TO` can't bind a
role name as a query parameter. Renaming the roles later is one environment
variable, not a grep across every migration file.

## Bootstrap and migrations

`db/bootstrap/001_roles_and_schema.sql` is an administrator-only,
once-per-database bootstrap. It is grouped with the migration files for easy
discovery, but it is deliberately excluded from the migrations because it
creates the migrator role that must already exist before they can run.

Normal versioned migrations live in `db/migrations` and are compiled into the
migration executable. `AGENTS.md` lists what every table migration needs.

The integration tests intentionally create and drop a fixture table and execute
hostile SQL. Run them through `cargo run -p rt-dev -- test`; its URLs are fixed
to the disposable local container and cannot inherit production credentials.

## Environment

- `DATABASE_URL`: runtime connection URL for the app role
- `MIGRATION_DATABASE_URL`: migration URL for the migrator role
- `DB_EXPECTED_ROLE`: the app role name, e.g. `realtalk_app`. The running
  server refuses to start unless `current_user` matches this. Migrations
  also read it, substituting it into every `GRANT`/`CREATE POLICY ... TO`
  statement — see "Database roles" above.
- `DB_EXPECTED_MIGRATOR_ROLE`: the migrator role name, e.g.
  `realtalk_migrator`. `migrate` refuses to run unless connected as this
  role, and substitutes it the same way `DB_EXPECTED_ROLE` is substituted.
- `DB_APPLICATION_NAME`: shown in PostgreSQL logs/monitoring; defaults to
  `api`.
- `DB_MAX_CONNS=5` initially; total across replicas must remain below the role's
  20-connection limit
- `CLERK_SECRET_KEY`: Clerk secret key. The API verifies each bearer token
  with it and maps the Clerk user ID to a stable `app.accounts` row on first
  use.
- `S3_ENDPOINT`, `S3_BUCKET`, `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY`,
  `S3_REGION` (optional, defaults to `auto`): any S3-compatible bucket
  (Cloudflare R2, Railway, AWS) that stores article pictures and mirrored
  listing photos. Set all four required ones to turn that on; set none to leave
  it off. Setting only some fails startup and names the missing ones.
  `S3_FORCE_PATH_STYLE=true` is only for older Railway buckets whose
  Credentials tab asks for path-style URLs.
- `GUIDES_S3_ENDPOINT`, `GUIDES_S3_BUCKET`, `GUIDES_S3_ACCESS_KEY_ID`,
  `GUIDES_S3_SECRET_ACCESS_KEY`, `GUIDES_S3_REGION` (optional, defaults to
  `auto`): the private bucket holding the free guide PDFs.
  `GET /api/v1/guides/{id}/link` returns a five-minute signed download link.
  Set the four required ones to turn it on; set none and the route answers 503.
- `PORT`: HTTP port
- `STRIPE_PRICE_ID_MONTHLY`, `STRIPE_PRICE_ID_YEARLY`: the only two Stripe
  Price IDs the subscription checkout accepts. Leave both unset to accept any
  subscription price ID.
- `YOUTUBE_CHANNEL_ID`: the masthead live banner shows only while this channel
  is live on YouTube. Unset = never live.
- `RENTCAST_API_KEY`: RentCast (rentcast.io) adds active for-sale listings to
  the map next to member-posted ones. Unset = member listings only. The free
  plan is 50 requests a month; the server caches each market's search for 24
  hours and each rent estimate for 30 days.
- `BRIDGE_SERVER_TOKEN`, `BRIDGE_DATASET_ID`: the Bridge Interactive
  (bridgeinteractive.com) MLS feed supplies the listing photo when a member
  looks up a property. Needs an MLS-approved server token and dataset ID.
  `BRIDGE_PHOTO_HOSTS` is a comma list of extra photo CDN hosts the MLS uses.
  Unset = the photo is read from the pasted Zillow, Realtor.com or Redfin page.

- `ARTICLE_REVIEWERS` / `ARTICLE_EDITOR_EMAILS`: who may review and edit
  articles, by Clerk user ID or verified email. Unset = nobody.
- `MCP_AUTHORIZATION_SERVER`, `MCP_RESOURCE_URL`, `SITE_URL`: the editor MCP
  (see below). Without `MCP_AUTHORIZATION_SERVER`, `/mcp` is not mounted.
- `SITE_URL` is also the base for article picture links
  (`SITE_URL/api/v1/article-images/...`), because the web site forwards `/api`
  to this server. Without it, picture links fall back to `BASE_URL`. Set it to
  `https://www.realtalkrealestate.com` on both the api and the articles worker:
  `api.realtalkrealestate.com` has no DNS record, so links built from
  `BASE_URL` don't load.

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

## Editor MCP

`/mcp` is a Model Context Protocol server (streamable HTTP, stateless) that
lets an editor's Claude read and edit articles: list, get, update, change
status, and list or restore revisions (`crates/editormcp`).

- **Sign-in is Clerk OAuth.** `/.well-known/oauth-protected-resource/mcp`
  names the Clerk Frontend API (`MCP_AUTHORIZATION_SERVER`) as the
  authorization server. Each request's bearer token is checked with Clerk's
  `oauth_applications/access_tokens/verify` API. Clerk's dashboard must
  have OAuth applications with dynamic client registration turned on, so
  claude.ai can register itself.
- **Only editors get in.** After the token check, the Clerk user must pass
  the same editor check as the site's Edit button (`ARTICLE_EDITOR_EMAILS` /
  `ARTICLE_REVIEWERS`). Everyone else gets 403.
- **Same rules as the site.** MCP edits go through
  the articles editorial service, which runs the same checks as the site's
  edit route.
- **Every edit is undoable.** Saving copies the old words into
  `app.article_revisions` in the same transaction, recording who edited and
  whether it was on the site or through Claude.
- **No new articles.** The source link, outlet and sentiment can't be
  changed, and articles can't be created, because stories come from
  the articles worker.

## Tests

Unit tests stay beside the code they test, and database tests live in each
crate's `tests/` directory. The database suite uses two disposable accounts to
test cross-account access, identity spoofing, SQL injection, role escalation,
DDL, RLS disabling, truncation, migration-table access, and pooled
session-state leakage.
