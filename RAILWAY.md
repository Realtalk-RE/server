# Deploying to Railway

This project deploys to Railway as three pieces in one project: a Postgres
database, a one-shot **migrate** service, and the long-running **api**
service. The migrate service is the only thing that ever holds migration
credentials; the api service never does.

```
┌────────────┐      MIGRATION_DATABASE_URL      ┌────────────┐
│  migrate   │ ───────────────────────────────▶ │            │
│ (one-shot) │                                   │  Postgres  │
└────────────┘                                   │            │
                                                  │            │
┌────────────┐         DATABASE_URL              │            │
│    api     │ ───────────────────────────────▶  │            │
│ (replicas) │ ◀── Railway load balancer ──┐      └────────────┘
└────────────┘                             │
      ▲                                    │
      └── scale by raising replica count ──┘
```

Every service builds the `Dockerfile` in this repository; only the start
command and environment variables differ. Railway uses a root `Dockerfile`
automatically, so no service needs a build command. The image holds the
binaries in its working directory and starts the API by default.

## 1. Provision Postgres

Add a Postgres database to the Railway project. Railway gives you an admin
connection string (superuser) — keep it only for the one-time bootstrap
below and in Railway's own secret storage; the application never uses it.

## 2. Bootstrap roles (one time, per environment)

`db/bootstrap/001_roles_and_schema.sql` is deliberately **not** run by
either service — it creates the migrator role that the migrations need to
already exist, and it needs the admin connection to do that. Run it once, manually:

```sh
railway connect postgres
\i db/bootstrap/001_roles_and_schema.sql
```

Then set passwords for both roles, out of band (the bootstrap script
intentionally never stores them):

```sql
ALTER ROLE realtalk_migrator PASSWORD '...';
ALTER ROLE realtalk_app PASSWORD '...';
```

Build `DATABASE_URL` and `MIGRATION_DATABASE_URL` from those two passwords
and Railway's Postgres host — see section 10
for what each role is allowed to do.
Repeat this step whenever you provision a new environment (staging,
production); it is not part of the versioned migration history, so `migrate`
will never run it for you.

`scripts/bootstrap-railway-db.sh "<postgres service name>"` does this step with
a logged-in, linked Railway CLI. Running it again changes nothing except that
it rotates both passwords.

## 3. The migrate service

Create a Railway service from the same repo. In its settings:

- **Build command:** none
- **Start command:** `./migrate up`
- **Restart policy:** Never. It's a one-shot job: it applies whatever
  migrations haven't run, exits 0, and Railway should leave it stopped
  instead of relaunching it in a loop.
- **Variables** (scoped to this service only — do not put these in a
  project-wide shared variable group, or the api service will inherit
  migration credentials it should never see):
  - `MIGRATION_DATABASE_URL` — the `realtalk_migrator` connection string
  - `DB_EXPECTED_ROLE` — `realtalk_app` (migrations render `__APP_ROLE__`
    into every `GRANT`/`CREATE POLICY ... TO`, so this must be set here too,
    not just on the api service)
  - `DB_EXPECTED_MIGRATOR_ROLE` — `realtalk_migrator`

Redeploy this service whenever a new migration ships. Watch its deploy log
for the migrations it applied, or that there were none,
then move to step 4. Because migrations in this repo are append-only and
additive (see `AGENTS.md`), the api service's currently
running code keeps working against the new schema even before it redeploys
— there's no hard ordering requirement, just a preference to apply schema
changes before the code that depends on them goes live.

## 4. The api service

Create a second Railway service from the same repo.

- **Build command:** none
- **Start command:** none (the image runs `./server`)
- **Variables** (service-scoped; notice `MIGRATION_DATABASE_URL` is absent
  — this service has no way to reach the database as the migrator role,
  by construction, not just by convention):
  - `DATABASE_URL` — the `realtalk_app` connection string
  - `DB_EXPECTED_ROLE` — `realtalk_app`
  - `DB_APPLICATION_NAME` — e.g. `realtalk-api`
  - `DB_MAX_CONNS` — see scaling math below
  - `BASE_URL`, `ALLOWED_ORIGINS`, `CLERK_SECRET_KEY`, `PORT`, and any
    domain-specific secrets from `.env.example`
- **Health checks:** point Railway's healthcheck at `GET /ready` (checks the
  database) and leave `GET /health` for an external uptime monitor that
  should stay green even during a database outage.

## 5. Scaling the api service

Railway scales a service horizontally by running more replicas of it; its
built-in load balancer distributes incoming requests across them without
any extra configuration — "duplicating the service" is the whole mechanism,
there's no separate load balancer resource to set up.

The one thing that doesn't scale for free is the database connection pool:
`realtalk_app` has a hard `CONNECTION LIMIT 20` set in the bootstrap SQL
(see `ROLE_CONN_LIMIT` in `crates/core/src/db.rs`). Every replica opens its own pool of up
to `DB_MAX_CONNS` connections, so:

```
replica_count × DB_MAX_CONNS ≤ 20
```

For example, 4 replicas at `DB_MAX_CONNS=5` uses the full budget. Going
beyond 4 replicas means lowering `DB_MAX_CONNS` per replica, or raising the
role's connection limit — the latter requires an admin to reconnect with
the Postgres admin credentials and run `ALTER ROLE realtalk_app CONNECTION
LIMIT <n>;` (bootstrap, not a migration, so it's a manual step like step 2).

## 6. Backups, deployment permissions, and alerting

- **Backups.** Railway's Postgres plugin keeps its own volume snapshots, but
  those live and die with the Railway project — they don't protect against
  deleting the project itself, and a snapshot restore is Railway's UI flow,
  not something this repo scripts. For a backup you control independently of
  Railway, run `scripts/backup.sh` with the Postgres admin connection string
  (the same one `db/bootstrap/001_roles_and_schema.sql` uses) on a schedule —
  a Railway cron service running this repo's image with `./backup.sh
  "$ADMIN_DATABASE_URL"` as its start command is the natural fit — and ship
  the output (`./backups/realtalk-*.dump`) to storage that outlives the
  Railway project, such as object storage. `scripts/backup.sh` must run as
  the admin role, not `realtalk_app`/`realtalk_migrator`: both have
  `NOBYPASSRLS`, so a backup taken as either would silently contain zero
  rows from every row-level-security-protected table.
- **Restoring.** `scripts/restore.sh <dump-file> <admin-database-url>`
  drops and recreates every object the backup contains, so never point it at
  a database whose current data you need. It needs the admin connection. It
  restores a `scripts/backup.sh` dump into a target database already
  bootstrapped with the same `realtalk_app`/`realtalk_migrator` role names
  (step 1–2 above, run against the new database before restoring into it).
  `crates/core/tests/restore.rs` runs both scripts end to end against the
  disposable test database as part of `cargo run -p rt-dev -- test` — insert a
  marker row, back up, delete the marker, restore, confirm it's back — so a
  change to either script that breaks recovery fails CI, not a real
  incident. Practice the full drill (provision a scratch Postgres on
  Railway, bootstrap it, restore the latest backup into it, smoke-test the
  API against it) on a schedule, not only when `cargo run -p rt-dev -- test`
  passes against the disposable container.
- **Restricting production deploys.** Require a pull request and passing CI
  (`.github/workflows/ci.yml`) before anything merges to `main` — enable
  GitHub branch protection on `main` requiring status checks and at least
  one review, once the repository has its first commit and the `main`
  branch exists (`gh api repos/{owner}/{repo}/branches/main/protection ...`,
  or the GitHub UI). On Railway, scope who can trigger a production deploy
  by restricting project membership and relying on Railway's "deploy on
  push to main" trigger instead of handing out manual deploy access; nobody
  should need to run a production deploy from their own machine.
- **Logging and alerts for critical failures.** Every unexpected failure
  already logs at `error` level in structured JSON (see
  `crates/core/src/logging.rs`), and `crates/middleware` makes a panic log at
  `error`
  instead of just closing the connection. Point whatever log drain or
  alerting rule your hosting/observability provider offers at
  `level=error` on this service's log stream — that single rule catches
  panics, authentication-service failures, and webhook-processing failures
  without this repo needing to integrate a specific alerting vendor's SDK.

## 7. The articles-worker service (cron)

A third, optional Railway service runs the articles worker: it fetches the
feeds in `ARTICLE_FEED_URLS`, rewrites any new items into RealTalk's own
voice via Claude, and stores them as `published`. It's a one-shot
command, the same shape as the migrate service, not a long-running process
- schedule it on a Railway cron trigger (e.g. hourly) the same way step 6
already recommends a cron service for `scripts/backup.sh`.

- **Build command:** none
- **Start command:** `./articles-worker`
- **Restart policy:** Never - it exits 0 when done; the cron trigger is what
  re-runs it, not a restart loop.
- **Variables** (service-scoped):
  - `DATABASE_URL` — the `realtalk_app` connection string (same role as the
    api service; this worker only ever inserts/reads rows a normal API
    request could, per `db/migrations/00004_articles.sql`'s RLS policies)
  - `DB_EXPECTED_ROLE` — `realtalk_app`
  - `ANTHROPIC_API_KEY`, `ANTHROPIC_MODEL` — Claude credentials for the
    rewrite step; `ANTHROPIC_WORKSPACE_ID` too if the key isn't scoped to a
    workspace (the API rejects every request without it)
  - `ARTICLE_FEED_URLS` — optional extra RSS/Atom feed URLs; the main list
    is `crates/articles/data/sources.json`
  - `X_BEARER_TOKEN` — X API token (paid tier) for the X list sources;
    without it they're skipped
  - `ARTICLE_MAX_PER_RUN` (default 30), `ARTICLE_MAX_AGE_HOURS` (default 72)

Each run fetches every source, cleans links, drops ads/gossip/filings,
off-topic items from broad sources and items older than the max age, keeps
one report per story, then rewrites the newest up to the per-run cap. Run
`cargo run -p rt-server --bin articles-worker -- --dry-run` to see what it would rewrite without
touching the database or calling Claude.

New articles land as `published` and show in `GET /api/v1/articles` right
away. Editors (`ARTICLE_EDITOR_EMAILS`) can unpublish or reject a story on
the web app's `/review` page.

`GET /api/v1/sitemap/articles` and `GET /api/v1/sitemap/posts` list up to
10,000 published articles and answered forum threads, newest first, with the
time each last changed. The web app builds `/sitemap.xml` from them.

## 8. The creators-worker service (cron)

An optional Railway service that fills `GET /api/v1/feed/creators` from the
accounts in `crates/creators/data/creators.json`. Until it has run, the
endpoint returns an empty list and the feed shows no creator cards.

- **Build command:** none
- **Start command:** `./creators-worker`
- **Restart policy:** Never
- **Schedule:** every 3 hours is enough. X bills for posts read, so a shorter
  interval costs more.
- **Variables** (service-scoped):
  - `DATABASE_URL`, `DB_EXPECTED_ROLE`: the same as the articles worker
  - `YOUTUBE_API_KEY`: the key the api service uses. A run costs two quota units
    per channel.
  - `X_BEARER_TOKEN`: the token the articles worker uses
  - `INSTAGRAM_ACCESS_TOKEN`, `INSTAGRAM_BUSINESS_ID`: a long-lived Meta token
    with Business Discovery access (`instagram_basic`,
    `instagram_manage_insights`, `pages_read_engagement`), and the ID of
    RealTalk's own Instagram business account

Podcasts, blogs and Bluesky need no key. A platform whose variables are missing
is skipped with a warning. The run fails only when no account could be read.

Run `cargo run -p rt-server --bin creators-worker -- --dry-run` to print what
would be saved without touching a database. It still calls each platform it has
a key for.

## 9. Rolling back

A bad deploy of the api service is a normal Railway rollback — redeploy the
previous build. A bad migration is not: per `AGENTS.md`,
migrations are append-only, so the fix is always a new forward migration,
never editing or re-running an old one. `migrate` only exposes
`up`/`status`/`version` — there is no `down` command to run against
Railway. Each migration's `-- +goose Down` block exists for local
development only; in an emergency, write and test the compensating forward
migration against the disposable test database (`cargo run -p rt-dev -- test`),
then ship it through the migrate service like any other change.

## 10. Database roles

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

## 11. Settings

- `DATABASE_URL`: runtime connection URL for the app role
- `MIGRATION_DATABASE_URL`: migration URL for the migrator role
- `DB_EXPECTED_ROLE`: the app role name, e.g. `realtalk_app`. The running
  server refuses to start unless `current_user` matches this. Migrations
  also read it, substituting it into every `GRANT`/`CREATE POLICY ... TO`
  statement — see section 10.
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
- Reminder emails run inside the api service, once a minute, and need `SITE_URL`
  for their links. Without it the api logs a warning at startup and sends none.
  They also use the Resend settings the api already has.

## 12. Editor MCP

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
