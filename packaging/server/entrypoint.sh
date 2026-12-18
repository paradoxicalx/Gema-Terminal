#!/bin/sh
set -eu

DB_DIR="$(dirname "${GEMA_DB_PATH:-/data/gema-server.db}")"

if [ "$(id -u)" -eq 0 ]; then
    mkdir -p "$DB_DIR"
    chown -R gema:gema "$DB_DIR"
    chmod 0700 "$DB_DIR"
    exec gosu gema "$@"
fi

exec "$@"
