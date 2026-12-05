#!/usr/bin/env bash
# Runs check-boundaries.sh against a fixture tree holding one violation per rule.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT

mkdir -p "$fixture/features/a" "$fixture/features/b" "$fixture/helper"
echo 'use sqlx::PgPool;' >"$fixture/features/a/handler.rs"
echo 'use proto::messages::X;' >"$fixture/features/a/service.rs"
echo 'use connectrpc::Y;' >"$fixture/features/a/repository.rs"
echo 'use crate::helper::AppError;' >"$fixture/features/a/types.rs"
echo 'use crate::features::b::Z;' >"$fixture/features/a/mapper.rs"
echo 'use crate::features::a::Z;' >"$fixture/features/b/mapper.rs"
echo 'use crate::features::a::Z;' >"$fixture/helper/auth.rs"
echo '// use sqlx::PgPool;' >"$fixture/features/a/handler_cookie.rs"
echo 'use async_trait::async_trait; use thiserror::Error;' >"$fixture/features/a/errors.rs"

actual="$(bash "$here/check-boundaries.sh" "$fixture" | sort || true)"
expected="$(printf '%s\n' \
  'features/a/handler.rs:1: handlers must not use sqlx or crate::db (go through the service)' \
  'features/a/mapper.rs:1: a feature must not import another feature' \
  'features/a/repository.rs:1: repositories must not use proto, connectrpc or AppError' \
  'features/a/service.rs:1: services must not use proto, connectrpc, AppError or sqlx' \
  'features/a/types.rs:1: types must not use proto, connectrpc, AppError or sqlx' \
  'features/b/mapper.rs:1: a feature must not import another feature' \
  'helper/auth.rs:1: helper must not depend on features' | sort)"

if [ "$actual" != "$expected" ]; then
  echo "unexpected check-boundaries output" >&2
  diff <(echo "$expected") <(echo "$actual") >&2 || true
  exit 1
fi

if bash "$here/check-boundaries.sh" "$fixture" >/dev/null; then
  echo "expected a non-zero exit status" >&2
  exit 1
fi
