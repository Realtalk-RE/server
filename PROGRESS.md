# Progress

## People search filters by role and market (2026-12-15)

- Done: GET /api/v1/people takes optional role and market and then returns only members who listed themselves as a pro with that role and market. Every person card now has role and market, empty when the member is not a listed pro. Unknown values give 400. No new migration; it reads the existing pros table, which anyone can read.
- Files: crates/forums src: domain/types.rs, domain/rules.rs, application/ports.rs, application/service.rs, storage/postgres.rs, integration/http.rs, integration/views.rs; tests in application/tests.rs, integration/http/tests.rs, crates/forums/tests/store.rs.
- Checks: cargo fmt --check, clippy -D warnings and cargo test --workspace passed (new tests for the filter rules and the JSON shape). The database test people_filter_by_listed_role_and_market skipped because there is no database here, so the SQL has not run.
- Differs from plan: the route table in routes.rs needed no change because /api/v1/people was already listed. The role and market lists are copied into forums, since forums and squad must not depend on each other.
- Parked: a squad-pro name or bio on the person card.
- Next: run the database tests where Docker exists, then build the web People page.

## Member follows on the server (2026-12-15)

- Done: members can follow and unfollow other members, search for members, and see who follows whom. The public profile now also shows follower and following counts and whether you follow that person.
- Files: db/migrations/00039_follows.sql (new, not applied); crates/forums src: domain/types.rs, domain/rules.rs, domain/error.rs, application/ports.rs, application/service.rs, storage/postgres.rs, integration/http.rs, integration/views.rs; tests in application/tests.rs, integration/http/tests.rs, crates/forums/tests/store.rs, crates/server/tests/routes.rs.
- Checks: cargo fmt --check passed; cargo clippy -D warnings passed; cargo test --workspace without a database passed (forums unit tests 62, route table test, layers test).
- Not checked: cargo run -p rt-dev -- test could not run because Docker is not installed on this computer. The new migration and the real database test (follows_end_to_end) have not run, so the SQL is unverified.
- Differs from plan: JSON keys use the existing snake_case style (display_name, avatar_url, is_following), not camelCase. A member without a profile gets 409 when trying to follow.
- Parked: a "who to follow" list from followers of people you follow; follow notifications; blocking.
- Next: run the database tests where Docker exists, then the owner applies migration 00039.
