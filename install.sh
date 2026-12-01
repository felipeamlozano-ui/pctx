#!/usr/bin/env bash
set -euo pipefail

REPO_URL="https://github.com/felipeamlozano-ui/pctx.git"
INSTALL_ROOT="${HOME}/.pctx"
SRC_DIR="${INSTALL_ROOT}/src"
BIN_DIR="${INSTALL_ROOT}/bin"

echo "[pctx] Instalando em ${INSTALL_ROOT}..."
command -v cargo >/dev/null 2>&1 || { echo "Rust/Cargo nao encontrado (https://rustup.rs/)"; exit 1; }
command -v git >/dev/null 2>&1 || { echo "Git nao encontrado"; exit 1; }

mkdir -p "${BIN_DIR}"

if [ -d "${SRC_DIR}/.git" ]; then
  git -C "${SRC_DIR}" pull --ff-only
else
  git clone "${REPO_URL}" "${SRC_DIR}"
fi

(cd "${SRC_DIR}" && cargo build --release)

cp "${SRC_DIR}/target/release/pctx" "${BIN_DIR}/pctx"
chmod +x "${BIN_DIR}/pctx"
rm -rf "${INSTALL_ROOT}/rules" && cp -R "${SRC_DIR}/rules" "${INSTALL_ROOT}/rules"

SKILL_SRC="${SRC_DIR}/skills/pctx-economy"
SKILL_DST="${HOME}/.gemini/antigravity/skills/pctx-economy"
if [ -d "${SKILL_SRC}" ]; then
  mkdir -p "${SKILL_DST}"
  cp -R "${SKILL_SRC}/." "${SKILL_DST}/"
  echo "[pctx] Skill pctx-economy instalada em ${SKILL_DST}"
fi

echo "[pctx] Concluido! Adicione ${BIN_DIR} ao PATH se necessario:"
echo "  export PATH=\"${BIN_DIR}:\$PATH\""
echo "[pctx] Painel web: pctx --workspace <seu-repo> panel --port 7878"
