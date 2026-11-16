# Code style rules

These rules describe how code in this repository is written. Follow them for
every change. When an existing file differs from a rule, match the existing
file style unless the change is specifically about fixing that file.

## Layout

- `main.go` is the composition root. It builds dependencies and mounts routes.
  Do not create a package that only re-exports route wiring.
- Domain packages live in `internal/<domain>` and use `domain.go`, `service.go`,
  `store.go`, and `http.go`. Keep a domain together rather than splitting it
  across layers.
- `domain.go` contains types only: domain structs, config types, constants, and
  the interfaces the rest of the package implements. Do not put functions,
  methods, or business logic in it.
- `service.go` contains the `<Domain>Service` struct, its `New<Domain>Service`
  constructor, the use-case methods, and the helper functions they use.
- `store.go` contains the persistence implementation, normally
  `Postgres<Domain>Store`, plus its `NewPostgres<Domain>Store` constructor and
  store methods.
- `http.go` contains the `HTTPHandler` struct, its `NewHTTPHandler` constructor,
  and the endpoint methods. Middleware may use a role name (for example
  `Authenticator`) instead of `HTTPHandler`.
- Shared infrastructure lives in packages such as `internal/auth`,
  `internal/logging`, and `internal/middleware` (rate limiting, HTTPS
  enforcement, panic recovery, security headers — cross-cutting HTTP
  concerns that do not belong to any one domain). Infrastructure may depend
  on domain packages; domain packages must not depend on infrastructure.
- Tests live beside the code they test and use the `_test.go` suffix.
- A package name must match its directory name. Never declare `package foo` in
  a directory called `bar`.
- The four-file rule, the package-name-matches-directory rule, the
  `Postgres<Domain>Store` naming, and the `Service`/`HTTPHandler` constructor
  pairing below are enforced mechanically by a `PreToolUse` hook
  (`.claude/hooks/enforce-go-server-architecture.cjs`, wired via
  `.claude/settings.json`) for every file under `internal/<domain>/`.
  `internal/logging` and `internal/middleware` are exempt, since they are
  shared infrastructure rather than a domain package. The hook only catches
  these mechanical cases — it can't tell whether a function is doing too
  much or whether a value should have been a type; that is a code-review
  judgment call, covered by the "Functional style" section below, not the
  hook.

## Naming and constructors

- Exported constructors are named `NewX`.
- Service structs are prefixed with their domain and end in `Service`, for
  example `ListingService`, `AccountService`, and `AuthService`. Their
  constructors are `New<Domain>Service`, not `NewService`.
- PostgreSQL implementations are named `Postgres<Domain>Store`, for example
  `PostgresListingStore` and `PostgresAccountStore`.
- Declare interfaces where they are consumed, not where they are implemented.
  Name them for the capability the consumer needs: `Creator`, `Store`,
  `Provisioner`, `ListingCreator`.
- Prefer small capability interfaces over large service interfaces.
- Acronyms follow Go convention: `HTTPHandler`, `userID`, `clerkUserID`.

## Functional style

- Keep each function doing one thing. If a function validates, transforms,
  and persists, split it into three: a `validate<X>Input` that checks
  shape, a step that transforms it, and the store call that persists it.
- Treat inputs as immutable: build and return a new value from a
  `validate<X>Input`-style function instead of mutating a parameter in
  place. The caller's struct must never change out from under it.
- Model domain concepts as types, not bare strings or ints. `CheckoutMode`,
  `ListingStatus`, and `Amenity` live in `domain.go` as named types with a
  closed set of constants, so an invalid value can never compile, let alone
  reach the database. A new state, mode, or kind gets a type and constants in
  `domain.go`, not a raw string compared inline in `service.go`.
- Prefer pure functions for validation and transformation: the same input
  always produces the same output, with no hidden I/O or shared mutable
  state. Isolate side effects — database calls, HTTP, email, Stripe — in
  `store.go` and the handful of service methods that call it.
- Inject non-determinism as fields instead of calling it inline. `now func()
  time.Time` and `newID func() uuid.UUID` on a service struct, defaulted to
  `time.Now` and `uuid.New` in its constructor, is what makes
  `CreateCheckoutSession` deterministic and testable without a mocking
  framework — never call `time.Now()` or `uuid.New()` directly inside
  use-case logic.

## Errors

- Define sentinel errors as `var ErrX = errors.New("...")` and compare with
  `errors.Is`.
- Wrap errors with context: `fmt.Errorf("insert subscription: %w", err)`.
- Translate persistence-specific errors at the store boundary. Keep database
  details such as PostgreSQL error codes out of services and handlers.
- Return user-safe messages from HTTP handlers. Log internal detail; do not put
  it in the response body.
- Never ignore an error silently. If an error is intentionally discarded, make
  that explicit with `_ =`.
- Do not panic for expected failures.

## Database

- Every query that reads or writes user-owned data runs through
  `db.WithUserTx`. Never query user-owned tables on a raw pool connection.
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
  `__APP_ROLE__`/`__MIGRATOR_ROLE__`; `cmd/migrate` renders every embedded
  migration through `migrations.Rendered` (`db/migrations/embed.go`),
  substituting the configured `DB_EXPECTED_ROLE`/`DB_EXPECTED_MIGRATOR_ROLE`
  values before handing the SQL to Goose. `db/bootstrap/` and `db/test/` SQL
  run through `psql` directly instead of Goose, so they take literal role
  names supplied on the `psql` command line, not the placeholders.
- Migrations are append-only. Fix a bad migration with a new migration.
- Fetch a collection with one query (`WHERE id = ANY($1)` or a join), never
  by looping a per-row query over results from an earlier query — that is an
  N+1 query bug.
- Every `List`-style query takes an explicit limit, capped server-side with
  a `DefaultListLimit`/`MaxListLimit` pair, so a client can never force an
  unbounded scan by passing a very large or missing limit.
- A business rule that must hold across concurrent requests is enforced by
  a database constraint, not a Go-level check-then-write — see
  `app.accounts`'s `clerk_user_id` uniqueness constraint
  (`db/migrations/00002_create_tables.sql`), which stops two concurrent
  signups from ever claiming the same identity. A read in Go, however
  careful, cannot see another transaction's uncommitted write.

## HTTP

- Limit request bodies with `http.MaxBytesReader`.
- Decode JSON with `json.Decoder`, call `DisallowUnknownFields`, and verify the
  body ends with a single JSON value.
- Authenticated handlers read the identity from `accounts.UserID(ctx)`. Never
  trust a user ID supplied in the request body or URL.
- Map domain errors to explicit status codes: `ErrInvalid*` to 400, missing
  identity to 401, ownership failures to 403, missing resources to 404, and
  conflicts to 409. Use 500 for unexpected failures.
- Write JSON responses with `Content-Type: application/json`.

## Authentication and identity

- External identity providers are wrapped behind a small verifier interface so
  handlers and tests never call the provider directly.
- Verified provider identities map to internal account IDs deterministically.
  Do not store or trust provider tokens.
- Identity is carried in `context` through `accounts.WithUserID` and read with
  `accounts.UserID`.
- Never log bearer tokens, credentials, or other secrets.

## Configuration

- Read configuration from environment variables only.
- Validate required configuration at startup and fail fast with a clear error.
- Do not provide defaults for secrets.
- Keep runtime credentials separate from migration credentials.

## Logging

- Use `log/slog` with structured attributes: `slog.Info("message", "key", value)`.
- Log at startup, shutdown, and unexpected failures. Do not log every request.
- Use the package `internal/logging` to configure the process logger.

## Comments

No code comments, including Go doc comments on exported identifiers. This is a
repo-wide rule (see the root `CLAUDE.md`, "No code comments") and a hook blocks
writes that add them.

- Make names, small functions, named constants, and types carry the meaning.
- Cover non-obvious behavior with a test named after it.
- Put the *why* of a decision in the commit message or PR description; lasting
  architecture notes go in this file or `README.md`.
- Delete dead code instead of commenting it out.
- Directives are allowed: `//go:embed`, `//go:build`, `//go:generate`, and
  `-- +goose ...` lines in migrations.
- If a linter flags missing doc comments on exports, disable that rule rather
  than adding comments.

## Tests

- Prefer table-driven tests for multiple cases.
- Use local stub structs that implement the consumer interface. Do not add a
  mocking framework.
- Tests must not require a live database or external network unless they live
  in an explicit integration test file.
- Run the full suite, including the disposable database tests, with
  `go run ./cmd/dev test`.

## Formatting and checks

Before considering work complete:

```sh
gofmt -l .
go build ./...
go vet ./...
go run ./cmd/dev test
```

`go run ./cmd/dev test` requires Docker and runs every test against a disposable
PostgreSQL container.
