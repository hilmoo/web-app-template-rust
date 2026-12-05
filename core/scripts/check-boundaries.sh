#!/usr/bin/env bash
# Import-boundary rules for core/src (replaces depguard). Prints `file:line: rule` per violation.
set -euo pipefail

src="${1:-$(cd "$(dirname "$0")/.." && pwd)/src}"
status=0

violations() {
  local file="$1" pattern="$2" rule="$3"
  { grep -nE "$pattern" "$file" || true; } | { grep -vE '^[0-9]+:[[:space:]]*//' || true; } | while IFS=: read -r line _; do
    echo "${file#"$src"/}:$line: $rule"
  done
}

check() {
  local out
  out="$(violations "$@")"
  if [ -n "$out" ]; then
    echo "$out"
    status=1
  fi
}

while IFS= read -r file; do
  name="$(basename "$file")"
  case "$name" in
    handler*.rs)
      check "$file" '\bsqlx\b|crate::db\b' "handlers must not use sqlx or crate::db (go through the service)"
      ;;
    service*.rs)
      check "$file" '\bproto::|\bconnectrpc\b|\bAppError\b|crate::helper::error|\bsqlx\b' \
        "services must not use proto, connectrpc, AppError or sqlx"
      ;;
    repository*.rs)
      check "$file" '\bproto::|\bconnectrpc\b|\bAppError\b' "repositories must not use proto, connectrpc or AppError"
      ;;
    types.rs)
      check "$file" '\bproto::|\bconnectrpc\b|\bAppError\b|\bsqlx\b' \
        "types must not use proto, connectrpc, AppError or sqlx"
      ;;
  esac

  feature="${file#"$src"/features/}"
  if [ "$feature" != "$file" ] && [[ "$feature" == */* ]]; then
    feature="${feature%%/*}"
    others="$(ls "$src/features" | sed 's/\.rs$//' | grep -vx "$feature" | paste -sd'|' - || true)"
    if [ -n "$others" ]; then
      check "$file" "crate::features::($others)\b" "a feature must not import another feature"
    fi
  fi
done < <(find "$src/features" -name '*.rs' | sort)

while IFS= read -r file; do
  check "$file" 'crate::features\b' "helper must not depend on features"
done < <(find "$src/helper" -name '*.rs' | sort)

exit "$status"
