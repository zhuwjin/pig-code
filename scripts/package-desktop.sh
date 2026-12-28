#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DESKTOP_DIR="${REPO_ROOT}/apps/desktop"
LEGACY_STAGE_DIR="${DESKTOP_DIR}/pig-daemon"

WITH_DAEMON=0
SKIP_RUST=0
TARGET=""
EXTRA_ARGS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --with-daemon)
      WITH_DAEMON=1
      shift
      ;;
    --skip-rust)
      SKIP_RUST=1
      shift
      ;;
    --target)
      TARGET="${2:-}"
      shift 2
      ;;
    *)
      EXTRA_ARGS+=("$1")
      shift
      ;;
  esac
done

if [[ -z "${TARGET}" ]]; then
  case "$(uname -s)" in
    Darwin) TARGET="macos" ;;
    Linux) TARGET="linux" ;;
    *) echo "Unsupported host OS; pass --target explicitly." >&2; exit 1 ;;
  esac
fi

rm -rf "${LEGACY_STAGE_DIR}"

(
  cd "${DESKTOP_DIR}"
  nsh package --target "${TARGET}" "${EXTRA_ARGS[@]}"
)

if [[ "${WITH_DAEMON}" -eq 1 ]]; then
  DAEMON_ARGS=()
  if [[ "${SKIP_RUST}" -eq 1 ]]; then
    DAEMON_ARGS+=(--skip-rust)
  fi
  "${REPO_ROOT}/scripts/package-daemon.sh" --target "${TARGET}" "${DAEMON_ARGS[@]}"
fi
