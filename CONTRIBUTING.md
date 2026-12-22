# Contributing to `pctx`

Obrigado por contribuir com o `pctx`! Este guia explica como configurar o ambiente, entender a arquitetura e enviar alterações com segurança e economia de contexto.

---

## 1. Pré-requisitos

- **Rust** (stable, edition 2021) via [rustup](https://rustup.rs/)
- **Git**
- **Python 3.10+** (opcional, apenas para `scripts/audit_browser_session.py`)
- **Antigravity** (opcional, para validar hooks `PreToolUse` / `SessionStart` / `Stop` e servidor MCP ao vivo)

---

## 2. Estrutura do repositório

| Caminho | Responsabilidade |
| :--- | :--- |
| `src/brain/` | SQLite WAL + FTS5 (`brain.db`), indexador incremental, hooks (`session-start`, `read-guard`, `browser-guard`, `cmd-guard`, `post-edit`, `stop`) e telemetria real |
| `src/core/ast/` | `AstSkeletonizer` (`tree-sitter`) e cache BLAKE3 |
| `src/core/packer/` | `LogEntropyFolder`, `kv_cache`, `knapsack` |
| `src/core/math/` | Scoring, `simhash`, saúde de contexto (`n_star`) |
| `src/core/handoff/` | Compilador de handoff |
| `src/vault/` | Sincronização e isolamento multi-projeto com `~/PctxVault` (`user_version = 3`, CAS atômico) |
| `src/mcp.rs` | Servidor MCP JSON-RPC 2.0 (`--profile minimal`) |
| `src/main.rs` | CLI (`setup`, `sync`, `brief`, `recall`, `fold-log`, `report`, `serve-mcp`, `hook`) |
| `tests/` | Suítes de contrato (`brain_suite.rs`, `vault_v2_suite.rs`, `economy_suite.rs`, etc.) |
| `scripts/` | Utilitários de auditoria (`audit_browser_session.py`) |
| `install.ps1` / `install.sh` | Instaladores unificados que compilam em `release`, copiam o binário e rodam `pctx setup` |

---

## 3. Setup de desenvolvimento

```powershell
# Windows (PowerShell)
git clone https://github.com/felipeamlozano-ui/pctx.git
cd pctx
cargo test --test brain_suite
cargo test --bin pctx
```

Para instalar e configurar no seu ambiente Antigravity local:

```powershell
# Windows
.\install.ps1

# Linux / macOS
./install.sh
```

---

## 4. Diretrizes para contribuições

### Código e contratos
- **Mínimo impacto:** faça alterações cirúrgicas e preserve os contratos de JSON dos hooks (`{"decision":"allow"}` / `{"decision":"deny","reason":"..."}`).
- **Performance de hooks:** qualquer hook `PreToolUse` deve permanecer em **`< 60 ms` (p50)**; evite subprocessos desnecessários (ex.: ler `.git/HEAD` direto do disco em vez de invocar `git rev-parse`).
- **Zero vazamento de escopo:** qualquer consulta ao Vault ou `brain.db` deve respeitar `scope IN ('global', 'project:<slug>', 'project:<slug>:role:<cargo>')`.
- **Testes obrigatórios:** adicione ou atualize testes em `tests/brain_suite.rs` (ou na suíte correspondente) para toda nova regra de guard, hook ou CLI.
- **Sem dados sensíveis:** nunca commite `.env`, tokens, chaves de API, bancos `.db` locais ou `transcript.jsonl` privados.

### Commits
Use [Conventional Commits](https://www.conventionalcommits.org/):

- `feat(guard): ...`
- `fix(vault): ...`
- `perf(hook): ...`
- `docs(readme): ...`
- `test(brain): ...`

---

## 5. Como testar e fazer benchmark antes do PR

```powershell
# Testes de contrato e unitários
cargo test --test brain_suite
cargo test --bin pctx

# Build release
cargo build --release

# Smoke test dos guards
'{"toolCall":{"name":"invoke_subagent","args":{"TypeName":"browser","Model":"flash","Prompt":"x"}}}' | .\target\release\pctx.exe hook browser-guard --max-script-bytes 4096
'{"toolCall":{"name":"run_command","args":{"CommandLine":"Get-Content foo.log"}}}' | .\target\release\pctx.exe hook cmd-guard
```

Para Pull Requests que alegam **economia de tokens** ou **ganho de latência**, inclua no corpo do PR:
1. Comando executado
2. Métrica **antes** vs. **depois** (`bytes`, `est_tok`, `p50/p95 ms` ou saída do `pctx report`)

---

## 6. Fluxo de Pull Request

1. Crie uma branch a partir da `main`: `git checkout -b feat/minha-mudanca`
2. Implemente e valide com `cargo test`
3. Atualize `README.md` se houver novo comando, flag ou mudança de comportamento
4. Abra o PR preenchendo o [template de Pull Request](.github/PULL_REQUEST_TEMPLATE.md)
