#!/usr/bin/env bash
set -euo pipefail

database_url="${1:-${DATABASE_URL:-}}"
if [ -z "$database_url" ]; then
	echo "usage: $0 <database-url>  (or set DATABASE_URL)" >&2
	exit 1
fi

backup_dir="${BACKUP_DIR:-./backups}"
mkdir -p "$backup_dir"

timestamp="$(date -u +%Y%m%dT%H%M%SZ)"
out_file="$backup_dir/realtalk-$timestamp.dump"

echo "Backing up to $out_file ..."
pg_dump --format=custom --file="$out_file" "$database_url"

echo "Done: $out_file ($(du -h "$out_file" | cut -f1))"
