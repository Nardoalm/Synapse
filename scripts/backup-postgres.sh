#!/bin/sh
set -eu
: "${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be provided through the environment}"
backup_dir=${BACKUP_DIR:-./backups}
mkdir -p "$backup_dir"
timestamp=$(date -u +%Y%m%dT%H%M%SZ)
docker compose exec -T postgres sh -eu -c 'export PGPASSWORD="$POSTGRES_PASSWORD"; pg_dump --username=synapse --dbname=synapse --format=custom' > "$backup_dir/synapse-$timestamp.dump"
find "$backup_dir" -type f -name 'synapse-*.dump' -mtime +14 -delete
echo "Created $backup_dir/synapse-$timestamp.dump"
