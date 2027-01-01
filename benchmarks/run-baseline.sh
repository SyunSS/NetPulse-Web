#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(dirname "$script_dir")"
binary="${NETPULSE_BINARY:-$repo_root/backend/target/release/netpulse-web}"
base_url="${NETPULSE_BASE_URL:-http://127.0.0.1:3100}"
server_pid=""

cleanup() {
  if [[ -n "$server_pid" ]]; then
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
  fi
}
trap cleanup EXIT

if ! curl -fsS -m 3 "$base_url/api/health" >/dev/null 2>&1; then
  if [[ ! -x "$binary" ]]; then
    echo "缺少旧版二进制: $binary" >&2
    exit 1
  fi
  echo "未检测到运行中的旧版服务，启动 $binary" >&2
  (cd "$repo_root" && exec "$binary") &
  server_pid=$!
  ready=0
  for _ in $(seq 1 60); do
    if curl -fsS -m 3 "$base_url/api/health" >/dev/null 2>&1; then
      ready=1
      break
    fi
    sleep 0.5
  done
  if [[ "$ready" -ne 1 ]]; then
    echo "旧版服务健康检查超时: $base_url/api/health" >&2
    exit 1
  fi
fi

NETPULSE_BASE_URL="$base_url" node "$script_dir/baseline.mjs"
