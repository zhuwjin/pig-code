#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${REPO_ROOT}/dist"

SKIP_RUST=0
TARGET=""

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
    --out-dir)
      OUT_DIR="${2:-}"
      shift 2
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 1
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

ARCH="$(uname -m)"
case "${ARCH}" in
  x86_64|amd64) ARCH="x64" ;;
  arm64|aarch64) ARCH="arm64" ;;
esac

if [[ "${SKIP_RUST}" -eq 0 ]]; then
  (
    cd "${REPO_ROOT}"
    cargo build --release --locked --bin pig-daemon
    if [[ "${TARGET}" == "linux" ]]; then
      cargo build --release --locked -p pig-core --bin pig-linux-sandbox
    fi
  )
fi

DAEMON_BIN="${REPO_ROOT}/target/release/pig-daemon"
if [[ ! -f "${DAEMON_BIN}" ]]; then
  echo "Missing release binary: ${DAEMON_BIN} (run without --skip-rust first)" >&2
  exit 1
fi

BUNDLE_NAME="pig-daemon-${TARGET}-${ARCH}"
BUNDLE_DIR="${OUT_DIR}/${BUNDLE_NAME}"
ARCHIVE_PATH="${OUT_DIR}/${BUNDLE_NAME}.tar.gz"

rm -rf "${BUNDLE_DIR}" "${ARCHIVE_PATH}"
mkdir -p "${BUNDLE_DIR}"
cp "${DAEMON_BIN}" "${BUNDLE_DIR}/pig-daemon"
chmod +x "${BUNDLE_DIR}/pig-daemon"

if [[ "${TARGET}" == "linux" ]]; then
  SANDBOX_BIN="${REPO_ROOT}/target/release/pig-linux-sandbox"
  if [[ ! -f "${SANDBOX_BIN}" ]]; then
    echo "Missing release binary: ${SANDBOX_BIN} (run without --skip-rust first)" >&2
    exit 1
  fi
  cp "${SANDBOX_BIN}" "${BUNDLE_DIR}/pig-linux-sandbox"
  chmod +x "${BUNDLE_DIR}/pig-linux-sandbox"
fi

tar -czf "${ARCHIVE_PATH}" -C "${BUNDLE_DIR}" .

echo "Packaged standalone daemon directory: ${BUNDLE_DIR}"
echo "Packaged standalone daemon archive:   ${ARCHIVE_PATH}"
