# RealTalk Server

Go API for RealTalk.

See `RAILWAY.md` for how this deploys: a one-shot migrate service plus a
horizontally scaled api service, split so the api service never holds
migration credentials.

## Developer command

The repository has one developer command:

```sh
go run ./cmd/dev setup
go run ./cmd/dev migrate
go run ./cmd/dev migration-status
go run ./cmd/dev test
go run ./cmd/dev run
```

`setup` creates an ignored `.env` from `.env.example` only when `.env` does
not already exist. It never overwrites credentials. Go does not automatically
load `.env`; `cmd/dev` exports it before running the API or migrations. Tests
use only the disposable local database described below.

## One-command tests

With Docker Desktop running, execute:

```sh
go run ./cmd/dev test
```

This command creates a disposable PostgreSQL container, bootstraps the local
database roles, applies all embedded Goose migrations, and runs every Go test.
It then removes the container and its data, including after a failed test.

The test command never reads `.env`. It hard-overrides `DATABASE_URL`,
`MIGRATION_DATABASE_URL`, `TEST_DATABASE_URL`, and
`TEST_MIGRATION_DATABASE_URL` with loopback-only URLs for the container, so a
Railway or production URL in your shell or `.env` cannot be used by tests.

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
administrator names when running it, and `cmd/migrate` renders every
embedded migration (see `db/migrations/embed.go`'s `Rendered`) with
`DB_EXPECTED_ROLE`/`DB_EXPECTED_MIGRATOR_ROLE` substituted in before handing
it to Goose, since `GRANT ... TO` and `CREATE POLICY ... TO` can't bind a
role name as a query parameter. Renaming the roles later is one environment
variable, not a grep across every migration file.

## Bootstrap and migrations

`db/bootstrap/001_roles_and_schema.sql` is an administrator-only,
once-per-database bootstrap. It is grouped with the migration files for easy
discovery, but it is deliberately excluded from Goose because it creates the
migrator role that must already exist before Goose can connect.

Normal versioned migrations live in `db/migrations` and are compiled into the
migration executable. Follow `db/migrations/README.md` for the required RLS,
grant, constraint, and indexing pattern.

The integration tests intentionally create and drop a fixture table and execute
hostile SQL. Run them through `go run ./cmd/dev test`; its URLs are fixed to the
disposable local container and cannot inherit production credentials.

## Environment

- `DATABASE_URL`: runtime connection URL for the app role
- `MIGRATION_DATABASE_URL`: migration URL for the migrator role
- `DB_EXPECTED_ROLE`: the app role name, e.g. `realtalk_app`. The running
  server refuses to start unless `current_user` matches this. Migrations
  also read it, substituting it into every `GRANT`/`CREATE POLICY ... TO`
  statement — see "Database roles" above.
- `DB_EXPECTED_MIGRATOR_ROLE`: the migrator role name, e.g.
  `realtalk_migrator`. `cmd/migrate` refuses to run unless connected as this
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
  (Cloudflare R2, Railway, AWS). Set all four required ones to turn on
  `POST /api/v1/uploads`; set none to leave it off. Setting only some fails
  startup and names the missing ones. `S3_FORCE_PATH_STYLE=true` is only for
  older Railway buckets whose Credentials tab asks for path-style URLs.
- `PORT`: HTTP port

## Uploads

Files never pass through the API. A signed-in client asks
`POST /api/v1/uploads` with `{"content_type": "image/jpeg", "size_bytes": 482113}`
and gets back `{method, url, key, headers, expires_at}`. It then sends the file
with that `method` to that `url`, with exactly those `headers`, within five
minutes. The type and byte count are part of the signature, so the bucket
rejects a different file. Keys are always `users/<account-id>/<uuid>.<ext>`,
chosen by the server, so a client can't write into another account's folder.
Accepted types and limits live in `internal/uploads/domain.go`: images
(jpeg, png, webp, heic) up to 15 MB, mp4 up to 500 MB, pdf up to 25 MB.

The bucket needs a CORS rule allowing `PUT` from the web origins in
`ALLOWED_ORIGINS` with the `Content-Type` header. Native apps don't need it.
The production bucket (`Media | realtalk`) has one allowing `PUT`/`GET`/`HEAD`
from `https://realtalkrealestate.com`, `https://www.realtalkrealestate.com` and
`http://localhost:5173`. Railway has no CORS screen, so changing it means an
S3 `PutBucketCors` call with the bucket's credentials, which replaces the
whole rule set.
Saving the returned `key` on whatever owns the file (an avatar, a listing
photo) is up to that feature's endpoint.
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

`cmd/articles-worker` rewrites each feed item with Claude (the Anthropic API,
`ANTHROPIC_API_KEY`, plus `ANTHROPIC_WORKSPACE_ID` when the key isn't scoped
to one workspace, and optional `ANTHROPIC_MODEL`). It writes in David's
voice: `internal/articles/david_voice.md` holds his style guide and verbatim
passages from his book, embedded at build time and sent as a cached system
prompt. The per-item rules in `buildRewritePrompt` keep him out of the copy
(byline stays "RealTalk Staff", no "I", no invented numbers). To tune the
voice, edit `david_voice.md` directly.

Every ingested article ends with a "Sources" section citing the original
outlet, headline, date and link (`internal/articles/citation.go`). It is part
of the stored body, so editors see it and can adjust it like any paragraph.

## Editor MCP

`/mcp` is a Model Context Protocol server (streamable HTTP, stateless) that
lets an editor's Claude read and edit articles: list, get, update, change
status, and list or restore revisions (`internal/editormcp`).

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
  `articles.EditorialService`, which runs the same `CleanEdit` checks as
  the site's edit route.
- **Every edit is undoable.** `UpdateContent` copies the old words into
  `app.article_revisions` in the same transaction, recording who edited and
  whether it was on the site or through Claude.
- **No new articles.** The source link, outlet and sentiment can't be
  changed, and articles can't be created, because stories come from
  `cmd/articles-worker`.

## Tests

Go tests stay beside the packages they test using the standard `_test.go`
naming convention. This gives tests direct package access and keeps ownership
clear. The database suite uses two disposable accounts to test cross-account
access, identity spoofing, SQL injection, role escalation, DDL, RLS disabling,
truncation, migration-table access, and pooled session-state leakage.
