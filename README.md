# `pctx` v3 — Núcleo de Contexto Persistente, Guardrails & Economia de Tokens

`pctx` é um motor em **Rust** de contexto persistente, economia máxima de tokens e memória multi-projeto, construído sobre **SQLite WAL + FTS5 + `tree-sitter` + `blake3` + `pulldown-cmark` + `serde_yaml`**, integrado ao **Obsidian Vault** (`~/PctxVault`).

---

## Novidades da `v3`

- **Guardrails `PreToolUse` completos:**
  - `read-guard --cap 250`: bloqueia dumps cegos de arquivos grandes e já devolve o **AST outline** (`tree-sitter`) com intervalos de linha no `reason` (**-98,3%** tokens em média nos 5 maiores arquivos do repo).
  - `browser-guard --max-script-bytes 4096`: bloqueia `evaluate_script` > 4 KB, bloqueia `wait_for` > `15000ms` e exige `Model="Gemini Helium (Low)"` (ou `flash_lite`; avisa que `"flash"` genérico cai em `hydrogen-tiered-high`).
  - `cmd-guard`: bloqueia `Get-Content` sem limite e `git diff` nus.
- **`SessionStart` unificado:** incorpora `compact_git_snapshot` (`.git/HEAD` lido direto do disco + `git status --short -uno`) no mesmo hook Rust (`session-start --sync-vault`), eliminando o hook duplicado do `agy-fast`.
- **Compressão de logs (`fold-log`) & Telemetria real (`report`):**
  - `pctx fold-log`: colapsa linhas repetitivas (**-97,2%**) e logs de build aprovados (**-99,6%**).
  - `pctx hook stop` grava métricas reais em `~/PctxVault/.pctx/telemetry.jsonl`, consultáveis via `pctx report`.
- **Instalador principal único:** `.\install.ps1` (Windows), `./install.sh` (Linux/macOS) ou `pctx.exe setup` configuram **binário + MCP minimal + todos os hooks v3 + skill** automaticamente.

---

## Benchmarks Reais (`v3`, `n=15` runs, `release`)

| Comando / Cenário | Latência (`p50`) | Tamanho / Economia |
| :--- | :---: | :--- |
| `brief --role orchestrator` | **33,9 ms** | ~300 tok (`1.202 B`) |
| `brief --role coder` | **35,1 ms** | ~246 tok (`987 B`) |
| `read-guard deny` *(com AST `tree-sitter`)* | **42,0 ms** | **-98,3%** vs. arquivo cheio (`184 KB → 3,1 KB` em 5 arquivos) |
| `browser-guard` *(allow / deny `wait_for`)* | **30,3–30,5 ms** | 21–166 B |
| `cmd-guard` *(allow / deny)* | **30,7–31,5 ms** | 21–170 B |
| `fold-log` *(erro repetitivo / `--passed`)* | < 35 ms | **-97,2% / -99,6%** |
| Replay top-20 sessões reais | — | **6** `evaluate_script > 4 KB` (~18K `output` tok), **68** `wait_for > 15s`, **11** leituras > 250L |

---

## Instalação Principal (1 comando)

### Windows (PowerShell)
```powershell
git clone https://github.com/felipeamlozano-ui/pctx.git
cd pctx
.\install.ps1
```
Opções: `-SkipBuild` (se já tiver `target\release\pctx.exe`), `-AutoRule` (injeta bloco curto em `GEMINI.md`), `-BinDir <caminho>`.

### Linux / macOS
```bash
git clone https://github.com/felipeamlozano-ui/pctx.git
cd pctx
./install.sh
```

### Direto pelo executável (`pctx.exe`)
Quem baixar apenas o binário compilado pode configurar todo o ambiente com um único comando:
```powershell
.\pctx.exe setup
```
Isso instala o binário em `~/.gemini/bin/pctx(.exe)` (com rename atômico no Windows se estiver em uso), configura `~/.gemini/config/mcp_config.json` (`--profile minimal`), grava todos os hooks em `~/.gemini/config/hooks.json` e instala a skill `pctx`.

---

## Referência CLI

| Comando | Descrição |
| :--- | :--- |
| `pctx setup [--auto-rule]` | Instala binário, MCP minimal, hooks v3 e skill |
| `pctx --workspace <WS> sync` | Sincroniza `~/PctxVault` para `.pctx/brain.db` |
| `pctx --workspace <WS> brief --role <cargo>` | Briefing compacto isolado por projeto e papel |
| `pctx --workspace <WS> recall "<query>"` | Busca FTS5 em memórias, símbolos AST ou Vault |
| `pctx --workspace <WS> checkpoint --role <cargo> --summary "..."` | Grava checkpoint em `handoff.md` |
| `pctx fold-log [--max-lines 40] [--passed]` | Comprime logs repetitivos ou colapsa build OK |
| `pctx report [--vault <dir>]` | Resume economia real (`telemetry.jsonl`) |
| `pctx serve-mcp --profile minimal` | Servidor MCP JSON-RPC 2.0 com 7 tools *lazy* |
| `pctx hook {session-start,read-guard,browser-guard,cmd-guard,post-edit,stop}` | Hooks do Antigravity |

## Auditoria de Sessões (Python)
```powershell
python scripts\audit_browser_session.py <conversation_id>
```

---

## Arquitetura & Isolamento (`user_version = 3`)

```text
~/PctxVault/
├── 00_global/                          # rules.md, browser-protocol.md, swarm-protocol.md
├── 01_projects/<slug>/roles/<cargo>/   # brief.md, tasks.md (CAS), handoff.md
└── 02_skills/<skill-id>/               # SKILL.md + _assets/
```

Toda consulta aplica filtro estrito:
```sql
scope IN ('global', 'project:<slug>', 'project:<slug>:role:<cargo>')
```

## Licença
MIT
