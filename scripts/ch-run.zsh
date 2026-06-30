#!/usr/bin/env zsh
# ch-run.sh — run one or more .sql files against ClickHouse
#
# Usage:
#   ch-run.sh path/to/file.sql                 # run a single file
#   ch-run.sh sql/schema                        # run every .sql in a dir (sorted)
#   ch-run.sh sql/schema sql/mv                 # multiple paths
#   ch-run.sh --instance analytical sql/mv      # target the analytical instance
#
# Configure connection details via env vars (put these in your shell rc or a
# .env file you source before using this script):
#   CH_MAIN_HOST, CH_MAIN_PORT, CH_MAIN_USER, CH_MAIN_PASSWORD, CH_MAIN_DB
#   CH_ANALYTICAL_HOST, CH_ANALYTICAL_PORT, CH_ANALYTICAL_USER, CH_ANALYTICAL_PASSWORD, CH_ANALYTICAL_DB
#
# Defaults to the "main" instance unless --instance analytical is passed.

set -euo pipefail

INSTANCE="main"
FILES=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --instance)
      INSTANCE="$2"
      shift 2
      ;;
    *)
      FILES+=("$1")
      shift
      ;;
  esac
done

if [[ ${#FILES[@]} -eq 0 ]]; then
  echo "Usage: ch-run.sh [--instance main|analytical] <file_or_dir> [more files/dirs...]" >&2
  exit 1
fi

case "$INSTANCE" in
  main)
    HOST="${CH_MAIN_HOST:-localhost}"
    PORT="${CH_MAIN_PORT:-8123}"
    USERNAME="${CH_MAIN_USER:-gumpla}"
    PASSWORD="${CH_MAIN_PASSWORD:-gumpla_dev_password}"
    DATABASE="${CH_MAIN_DB:-gumpla}"
    ;;
  analytical)
    HOST="${CH_ANALYTICAL_HOST:-localhost}"
    PORT="${CH_ANALYTICAL_PORT:-8123}"
    USERNAME="${CH_MAIN_USER:-gumpla}"
    PASSWORD="${CH_MAIN_PASSWORD:-gumpla_dev_password}"
    DATABASE="${CH_ANALYTICAL_DB:-gumpla}"
    ;;
  *)
    echo "Unknown instance: $INSTANCE (expected 'main' or 'analytical')" >&2
    exit 1
    ;;
esac

# Collect all .sql files from the given paths, expanding directories.
SQL_FILES=()
for path in "${FILES[@]}"; do
  if [[ -d "$path" ]]; then
    while IFS= read -r -d '' f; do
      SQL_FILES+=("$f")
    done < <(find "$path" -maxdepth 1 -name '*.sql' -print0 | sort -z)
  elif [[ -f "$path" ]]; then
    SQL_FILES+=("$path")
  else
    echo "Warning: '$path' not found, skipping" >&2
  fi
done

if [[ ${#SQL_FILES[@]} -eq 0 ]]; then
  echo "No .sql files found in the given paths." >&2
  exit 1
fi

CLIENT_ARGS=(--host "$HOST" --port "$PORT" --user "$USERNAME" --database "$DATABASE" --multiquery)
if [[ -n "$PASSWORD" ]]; then
  CLIENT_ARGS+=(--password "$PASSWORD")
fi

for f in "${SQL_FILES[@]}"; do
  echo "── running: $f [$INSTANCE] ──"
  if clickhouse-client "${CLIENT_ARGS[@]}" --queries-file "$f"; then
    echo "   ok"
  else
    echo "   FAILED: $f" >&2
    exit 1
  fi
done
