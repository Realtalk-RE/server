# Progress

## Member follows on the server (2026-12-15)

- Done: members can follow and unfollow other members, search for members, and see who follows whom. The public profile now also shows follower and following counts and whether you follow that person.
- Files: db/migrations/00039_follows.sql (new, not applied); crates/forums src: domain/types.rs, domain/rules.rs, domain/error.rs, application/ports.rs, application/service.rs, storage/postgres.rs, integration/http.rs, integration/views.rs; tests in application/tests.rs, integration/http/tests.rs, crates/forums/tests/store.rs, crates/server/tests/routes.rs.
- Checks: cargo fmt --check passed; cargo clippy -D warnings passed; cargo test --workspace without a database passed (forums unit tests 62, route table test, layers test).
- Not checked: cargo run -p rt-dev -- test could not run because Docker is not installed on this computer. The new migration and the real database test (follows_end_to_end) have not run, so the SQL is unverified.
- Differs from plan: JSON keys use the existing snake_case style (display_name, avatar_url, is_following), not camelCase. A member without a profile gets 409 when trying to follow.
- Parked: a "who to follow" list from followers of people you follow; follow notifications; blocking.
- Next: run the database tests where Docker exists, then the owner applies migration 00039.
