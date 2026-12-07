#!/usr/bin/env bash
set -euo pipefail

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

  cargo run -p rt-dev -- migrate
SUMMARY
