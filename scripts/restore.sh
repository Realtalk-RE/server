#!/usr/bin/env bash
set -euo pipefail

if [ $# -ne 2 ]; then
	echo "usage: $0 <backup-file> <database-url>" >&2
	exit 1
fi

backup_file="$1"
database_url="$2"

if [ ! -f "$backup_file" ]; then
	echo "no such backup file: $backup_file" >&2
	exit 1
fi

echo "Restoring $backup_file into the target database ..."
pg_restore --clean --if-exists --dbname="$database_url" "$backup_file"

echo "Restore complete."
