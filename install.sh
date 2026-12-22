#!/usr/bin/env bash
set -euo pipefail

REPO_URL="https://github.com/felipeamlozano-ui/pctx.git"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INSTALL_ROOT="${HOME}/.pctx"
BIN_DIR="${HOME}/.gemini/bin"

echo "[pctx v3] Instalador unificado"
command -v cargo >/dev/null 2>&1 || { echo "Rust/Cargo nao encontrado (https://rustup.rs/)"; exit 1; }

mkdir -p "${BIN_DIR}" "${INSTALL_ROOT}"

if [ -f "${SCRIPT_DIR}/Cargo.toml" ]; then
  SRC_DIR="${SCRIPT_DIR}"
else
  SRC_DIR="${INSTALL_ROOT}/src"
  command -v git >/dev/null 2>&1 || { echo "Git nao encontrado"; exit 1; }
  if [ -d "${SRC_DIR}/.git" ]; then
    git -C "${SRC_DIR}" pull --ff-only
  else
    git clone "${REPO_URL}" "${SRC_DIR}"
  fi
fi

(cd "${SRC_DIR}" && cargo build --release)

cp -f "${SRC_DIR}/target/release/pctx" "${BIN_DIR}/pctx"
chmod +x "${BIN_DIR}/pctx"
rm -rf "${INSTALL_ROOT}/rules" && cp -R "${SRC_DIR}/rules" "${INSTALL_ROOT}/rules"

"${BIN_DIR}/pctx" --rules "${INSTALL_ROOT}/rules" setup

echo "[pctx v3] Pronto! Adicione ${BIN_DIR} ao PATH se necessario:"
echo "  export PATH=\"${BIN_DIR}:\$PATH\""
echo "[pctx v3] Verifique com: ${BIN_DIR}/pctx report"
