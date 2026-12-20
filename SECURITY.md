# Open security items

Every item here is either not done or not checked by a test or CI. Items a
test or CI step enforces were removed from this list.

## Not done

- [ ] Implement secure token expiration and revocation. Clerk issues
  short-lived session JWTs and lets you revoke a session from the Clerk
  dashboard/API, but nothing in this codebase adds a local revocation check
  (e.g. a `revoked_at` on `app.accounts` checked on every request), so a
  revoked-at-Clerk session is only rejected once its JWT naturally expires
  rather than immediately. Close this by adding that column and checking it
  in `AuthService` in `crates/auth`.
- [ ] Configure automated database backups. `scripts/backup.sh` exists and
  `crates/core/tests/restore.rs` checks the backup/restore round trip works,
  but nothing runs `backup.sh` on a schedule yet. Wire that into a Railway
  cron service (or a CI scheduler) per `RAILWAY.md` §6.
- [ ] Restrict production deployment permissions. `.github/workflows/ci.yml`
  runs the tests, but GitHub branch protection on `main` (required
  reviews/status checks) is not confirmed. See `RAILWAY.md` §6.
- [ ] Run automated tests before deployment. Railway deploys every push to
  `main` whether or not CI passed.
- [ ] Prevent overlapping property bookings, and test concurrent booking
  attempts. There is no booking concept yet. When a domain with a "must hold
  across concurrent requests" rule is added, enforce it with a database
  constraint (an `EXCLUDE USING gist` for a date-range overlap, a `UNIQUE`
  constraint for a one-per-something rule), not a check-then-write in the
  server.

## Done by hand or by convention, with no test or CI check

- [ ] Use transactions for multi-step operations
- [ ] Prevent N+1 query problems
- [ ] Create indexes for frequently queried columns
- [ ] Implement pagination and query limits
- [ ] Never expose database credentials in logs
- [ ] Keep PostgreSQL inaccessible from the public internet
- [ ] Monitor slow queries and connection usage
- [ ] Validate and sanitize inputs where appropriate (tested per domain, no
  check that every route does it)
- [ ] Configure HTTP server timeouts
- [ ] Log authentication failures and sensitive operations
- [ ] Avoid logging passwords, tokens, or sensitive user data
- [ ] Store production secrets in Railway environment variables
- [ ] Protect Railway and GitHub accounts with MFA
- [ ] Configure service monitoring (the `/health` and `/ready` routes are
  tested; an external monitor is not confirmed)
- [ ] Never embed secret API keys in public clients
- [ ] Use role-based or permission-based authorization where needed. There is
  no `role` column or RBAC flag; authorization is row ownership plus the
  article editor list. Add an explicit role system when a feature needs a
  permission that isn't ownership (e.g. a support/admin account).
- [ ] Use short-lived credentials where practical
- [ ] Write failing tests before implementing critical business rules
- [ ] Test database transactions and rollbacks
- [ ] Run migrations through a controlled deployment process
- [ ] Configure logging and alerts for critical failures
- [ ] Practice the full restore drill and incident response on a schedule
  (`RAILWAY.md` §6)
