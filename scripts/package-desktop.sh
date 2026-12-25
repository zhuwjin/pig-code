#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DESKTOP_DIR="${REPO_ROOT}/apps/desktop"
STAGE_DIR="${DESKTOP_DIR}/pig-daemon"

SKIP_RUST=0
TARGET=""
EXTRA_ARGS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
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

if [[ "${SKIP_RUST}" -eq 0 ]]; then
  (
    cd "${REPO_ROOT}"
    cargo build --release --locked --bin pig-daemon
    if [[ "${TARGET}" == "linux" ]]; then
      cargo build --release --locked -p pig-core --bin pig-linux-sandbox
    fi
  )
fi

rm -rf "${STAGE_DIR}"
mkdir -p "${STAGE_DIR}"
cp "${REPO_ROOT}/target/release/pig-daemon" "${STAGE_DIR}/pig-daemon"
chmod +x "${STAGE_DIR}/pig-daemon"

if [[ "${TARGET}" == "linux" && -f "${REPO_ROOT}/target/release/pig-linux-sandbox" ]]; then
  cp "${REPO_ROOT}/target/release/pig-linux-sandbox" "${STAGE_DIR}/pig-linux-sandbox"
  chmod +x "${STAGE_DIR}/pig-linux-sandbox"
fi

cd "${DESKTOP_DIR}"
exec nsh package --target "${TARGET}" "${EXTRA_ARGS[@]}"
