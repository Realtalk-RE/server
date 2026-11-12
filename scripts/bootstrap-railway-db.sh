#!/usr/bin/env bash
set -euo pipefail

# Bootstraps a fresh Railway Postgres service: creates the realtalk_migrator/
# realtalk_app roles, the app schema, and the locked-down default privileges
# db/bootstrap/001_roles_and_schema.sql defines — the one-time setup every new
# Railway Postgres needs before `go run ./cmd/dev migrate` can run against it.
#
# Usage (from apps/server):
#   ./scripts/bootstrap-railway-db.sh "Postgres | realtalk"
#
# Requires the Railway CLI, already logged in and linked to the right project
# (`railway link`). Piping the SQL in as a file (rather than pasting it
# interactively into `railway connect`) avoids a pasted multi-line DO block
# getting mangled by the terminal.
#
# Safe to re-run: the underlying SQL guards every CREATE with IF NOT EXISTS,
# so running this again against an already-bootstrapped database is a no-op
# except for rotating both passwords.

if [ $# -ne 1 ]; then
	echo "usage: $0 <railway-postgres-service-name>" >&2
	exit 1
fi

service="$1"
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
bootstrap_sql="$script_dir/../db/bootstrap/001_roles_and_schema.sql"

app_password=$(openssl rand -base64 32 | tr -d '=+/')
migrator_password=$(openssl rand -base64 32 | tr -d '=+/')

tmp_sql=$(mktemp)
trap 'rm -f "$tmp_sql"' EXIT

{
	echo '\set ON_ERROR_STOP on'
	cat "$bootstrap_sql"
	echo
	echo "ALTER ROLE realtalk_migrator PASSWORD '$migrator_password';"
	echo "ALTER ROLE realtalk_app PASSWORD '$app_password';"
} >"$tmp_sql"

echo "Bootstrapping \"$service\" ..."
railway connect "$service" <"$tmp_sql"

cat <<SUMMARY

Done. realtalk_migrator and realtalk_app now exist on "$service" with fresh
passwords. Add these to .env (fill in the local port from the tunnel you open
below):

  DATABASE_URL="postgresql://realtalk_app:$app_password@127.0.0.1:15432/railway"
  MIGRATION_DATABASE_URL="postgresql://realtalk_migrator:$migrator_password@127.0.0.1:15432/railway"
  DB_EXPECTED_ROLE="realtalk_app"
  DB_EXPECTED_MIGRATOR_ROLE="realtalk_migrator"

Open the tunnel those URLs connect through (leave it running in its own
terminal) with:

  railway connect "$service" --tunnel-only -P 15432

Then apply the schema migrations with:

  go run ./cmd/dev migrate
SUMMARY
