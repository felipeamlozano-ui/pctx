# `pctx` v3.2 — Núcleo de Contexto Persistente, Mini-LSP Local, Guardrails Endurecidos & Quota

`pctx` é um motor em **Rust** de contexto persistente, economia máxima de tokens e memória multi-projeto, construído sobre **SQLite WAL + FTS5 + `tree-sitter` + `petgraph` + `blake3` + `pulldown-cmark` + `serde_yaml`**, integrado ao **Obsidian Vault** (`~/PctxVault`).

---

## Novidades da `v3.2`

- **`read-guard` Unificado (Segredos + Anti-Bypass de Faixa):**
  - Substitui hooks locais duplicados (como `guard.mjs`), bloqueando arquivos sensíveis **antes** da checagem de linhas: `.env`, `.env.*`, `.npmrc`, `.netrc`, `*.pem`, `*.key`, `*.p12`, `*.pfx`, `*.jks`, `*.keystore`, `id_rsa`, `id_ed25519`, `id_dsa`, `id_ecdsa` (normalizando ADS Windows `::$DATA`, trailing dot/space e `canonicalize` de symlinks). Templates `.env.example`, `.env.sample` e `.env.template` permanecem liberados.
  - Fecha bypasses de range (`EndLine - StartLine + 1 > cap`, `StartLine` sem `EndLine`, `EndLine` sem `StartLine`), normaliza `StartLine=0`, rejeita `EndLine < StartLine`, corrige off-by-one de `line_count` com `\n` final, verifica `MAX_INSPECT_BYTES` (2 MB) antes de `fs::read`, bloqueia dumps binários/1-linha e usa `{cap}` dinâmico na mensagem com outline AST (`tree-sitter` para Dart, Python, Rust, TS/JS, C/C++).
- **`cmd-guard` Por Segmento (PowerShell-Aware):**
  - Divide comandos em `;` e `\n` respeitando aspas e **escape PowerShell com backtick** (`` ` ``).
  - Avalia limites por **tokens exatos** (evita bypass por substring como `report--format.txt` ou por `Select-Object` sem `-First`/`-Last` / em outro segmento) e ignora `2>&1` / `->` ao detectar redirecionamento de arquivo.
  - Suporta `git.exe`, valida o subcomando real pulando flags globais (`-C`, `-c`, `--git-dir`, `--work-tree`, `--namespace`), bloqueia `git show <rev>:<path>` e qualquer `git diff` sem path posicional (`-U3`, `--no-color`, `--cached`, `--staged`), além de `Get-Content` e aliases (`gc`, `cat`, `type`). Zero falsos positivos em `git commit -m "show a:b"` ou strings JSON.
- **`pctx quota` Sem Falsos Positivos:**
  - Remove o match pré-parse na linha JSON inteira; `hook_denies` agora inspeciona apenas o campo `error` (string ou objeto/array JSON não-vazio) e `content` em entradas `ERROR`, ignorando `null`, `""`/whitespace, `{}` e `[]`.
- **`SessionStart` / `pctx brief` Enxuto:**
  - Filtra `COALESCE(status, 'active') = 'active' AND COALESCE(doc_id, '') != 'core-rules'`, evitando duplicar no boot o que já vem em `<user_rules>` e permitindo arquivar notas diagnósticas como `type: reference` (ainda acessíveis via `pctx_recall`).

---

## Novidades da `v3.1`

- **Mini-LSP Local Persistente (`SCHEMA_VERSION = 4`):**
  - Substitui a dependência do plugin remoto `graphify`.
  - Extração estruturada via `tree-sitter` (`rs`, `py`, `js/jsx`, `ts/tsx`, `dart`, `c/h`, `cpp/cc/hpp`) com `container`, `qualified_name`, `visibility`, `end_line`, imports estruturados e call sites reais (`src/core/graph/extractor.rs`).
  - Resolução cross-file por confiança (`mesmo arquivo 0.95` → `import explícito 0.90` → `importado 0.85` → `receiver/container 0.80` → `dono único global 0.65`) em `src/core/graph/resolver.rs`.
  - Persistência incremental por `blake3` nas tabelas `graph_files`, `graph_symbols`, `graph_imports`, `graph_calls` e `graph_edges` (`ON DELETE CASCADE`), com queries `query_callers`, `query_callees`, `query_impact` e `query_tests_for` (`src/core/graph/store.rs`).
- **Auditoria de Cota Nativa (`pctx quota`):**
  - Lê `transcript_full.jsonl` (tokens na raiz + fallback `usage`/`metadata.usage`, `status` case-insensitive) e exibe `CALLS`, `PEAK_CTX`, `OUT_TOK`, `CACHE%`, `ERRS`, `DENY`, modelo dominante e flags de gargalo (`--last N`, `--json`).
- **Guardrails `PreToolUse` & `PostToolUse` Endurecidos:**
  - `browser-guard --max-script-bytes 4096`: cobre `mcp_chrome_devtools_.*|webview_browser|invoke_subagent`; permite `low` e `medium` (`Gemini Helium (Low)`, `Gemini Helium (Medium)`, `flash_lite`), bloqueia `high`/`xhigh`/`flash` salvo `[allow-heavy-model]` (case-insensitive); teto de **8 `wait_for`** (`timeout <= 15000ms`) e **circuit-breaker após 2 erros consecutivos** de Chrome/timeout (`post-browser`).
  - `cwd-guard`: bloqueia chamadas `agy-fast` (`fast_batch_search`, `fast_apply_edits`, `fast_run_checks`) sem `cwd` explícito.
  - `post-edit`: detecta 2 falhas consecutivas de `edit_file` (`target content not found`) no mesmo arquivo e orienta reler a janela exata ou usar `apply_edits` sem bounds.
  - `read-guard --cap 250`: bloqueia dumps cegos e devolve **AST outline** (`tree-sitter`) sugerindo `agy-fast batch_search`, `quick_outline` ou `read_file(StartLine, EndLine<=200)`.
  - `cmd-guard`: bloqueia `Get-Content` sem limite e `git diff` nus.
- **Compactação consciente (`/compact`):** sem alerta artificial em 100k — mantém o auto-compact nativo (~256k) do Antigravity e recomenda `/compact <o que manter>` manual ao fechar marcos longos.
- **Instalador Windows auto-contido (`pctx-windows-setup.exe`):** embute `pctx.exe`, isola toda a estrutura do `~/PctxVault`, verifica pré-requisitos (`git`, `powershell`), instala atomicamente em `~/.gemini/bin/pctx.exe` e executa `pctx setup --auto-rule` + `pctx sync`.

---

## Benchmarks & Economia Estimada (`v3.1`, auditoria de 21 sessões reais)

Base real auditada: **1.217 chamadas de API / 118,05M tokens processados** (`11,05M` uncached + `107,00M` cache read + `795k` output).

| Frente de Otimização | Economia Estimada | Base Real Auditada |
| :--- | :---: | :--- |
| Browser Circuit-Breaker (`wait_for <= 8`, 2 erros = parar, `low`/`medium`) | **~30%–36%** (~35M–42M tok) | 3 sessões browser somaram **49,6%** do total (`d0bd13b0`: 55 erros Chrome, 69 `wait_for`, 347k pico) |
| Remoção de plugins MCP ociosos (6 servers / 945 tools *lazy*) | **~5%–8%** (~6M–10M tok) | Cold-start caiu de **18k–20k** para **~12k–14k** em cada chamada |
| `cwd-guard` + `post-edit` retry guard + `read-guard` AST outline | **~3%–5%** (~3M–6M tok) | Elimina 21 retries de `edit_file` + `cwd` faltando + 23 `hook-denies` |
| **Total estimado combinado** | **~38%–49%** *(garantido com uso disciplinado)* | **+ economia fixa do `pctx` v3 (`read-guard` -98,3%, `fold-log` -97,2%/-99,6%)** |

| Comando / Cenário | Latência (`p50`) | Tamanho / Economia |
| :--- | :---: | :--- |
| `brief --role orchestrator` | **33,9 ms** | ~300 tok (`1.202 B`) |
| `brief --role coder` | **35,1 ms** | ~246 tok (`987 B`) |
| `read-guard deny` *(com AST `tree-sitter`)* | **42,0 ms** | **-98,3%** vs. arquivo cheio |
| `browser-guard` *(allow / deny `wait_for`)* | **30,3–30,5 ms** | 21–166 B |
| `fold-log` *(erro repetitivo / `--passed`)* | < 35 ms | **-97,2% / -99,6%** |
| `pctx quota --last 21` | < 150 ms | Telemetria exata (`diff = 0` vs `transcript_full.jsonl`) |

---

## Instalação Principal

### Instalador Windows Universal `.exe` (Recomendado)
Baixe `pctx-windows-setup.exe` na página de [Releases](https://github.com/felipeamlozano-ui/pctx/releases/latest) e execute:
```powershell
.\pctx-windows-setup.exe
```
Auto-contido (embute `pctx.exe`), cria/isola `~/PctxVault`, verifica pré-requisitos, instala atomicamente em `~/.gemini/bin/pctx.exe`, configura MCP minimal + hooks `v3.2` + skill e executa o `sync` inicial.

Opções: `--bin-dir <DIR>`, `--vault-dir <DIR>` (default `~/PctxVault`), `--no-auto-rule`, `--quiet`.

Para compilar o instalador `.exe` localmente:
```powershell
.\installer\build_installer.ps1 -SkipBuild
```

### Windows (PowerShell)
```powershell
git clone https://github.com/felipeamlozano-ui/pctx.git
cd pctx
.\install.ps1
```
Opções: `-SkipBuild`, `-AutoRule`, `-BinDir <caminho>`.

### Linux / macOS
```bash
git clone https://github.com/felipeamlozano-ui/pctx.git
cd pctx
./install.sh
```

### Direto pelo executável (`pctx.exe`)
```powershell
.\pctx.exe setup
```

---

## Referência CLI

| Comando | Descrição |
| :--- | :--- |
| `pctx setup [--auto-rule]` | Instala binário, MCP minimal, hooks `v3.1` e skill |
| `pctx quota [--last 21] [--json]` | Audita tokens reais, cache hit, erros e gargalos |
| `pctx --workspace <WS> sync` | Sincroniza `~/PctxVault` para `.pctx/brain.db` |
| `pctx --workspace <WS> brief --role <cargo>` | Briefing compacto isolado por projeto e papel |
| `pctx --workspace <WS> recall "<query>"` | Busca FTS5 em memórias, símbolos AST ou Vault |
| `pctx --workspace <WS> checkpoint --role <cargo> --summary "..."` | Grava checkpoint em `handoff.md` |
| `pctx fold-log [--max-lines 40] [--passed]` | Comprime logs repetitivos ou colapsa build OK |
| `pctx report [--vault <dir>]` | Resume economia real (`telemetry.jsonl`) |
| `pctx serve-mcp --profile minimal` | Servidor MCP JSON-RPC 2.0 com 7 tools *lazy* |
| `pctx hook {session-start,read-guard,browser-guard,cwd-guard,cmd-guard,post-edit,post-browser,stop}` | Hooks do Antigravity |

## Arquitetura & Isolamento (`SCHEMA_VERSION = 4`)

```text
~/PctxVault/
├── 00_global/                          # rules.md, browser-protocol.md, swarm-protocol.md
├── 01_projects/<slug>/roles/<cargo>/   # brief.md, tasks.md (CAS), handoff.md
└── 02_skills/<skill-id>/               # SKILL.md + _assets/
```

Persistência Mini-LSP em `.pctx/brain.db`: `graph_files`, `graph_symbols`, `graph_imports`, `graph_calls`, `graph_edges` (FK `ON DELETE CASCADE`).

## Skills Sob Demanda (Progressive Disclosure / Zero-Bloat)

O `pctx` mantém skills especializadas em **3 camadas** para não inflar o contexto padrão:

1. **Camada 0 (Núcleo):** apenas um ponteiro mínimo (gatilho + comando) em `skills/pctx/SKILL.md`.
2. **Camada 1 (`SKILL.md`):** carregada sob demanda via `pctx skill get <id>` ou `pctx_skill(action="get", id="<id>")`.
3. **Camada 2 (`references/*.md`):** carregada seletivamente via `--ref <modulo>` ou `ref: "<modulo>"`.

```bash
pctx skill list                                      # índice compacto (Camada 0)
pctx skill get ui-design                             # SKILL.md completo (Camada 1)
pctx skill get ui-design --ref archetypes            # apenas 1 referência (Camada 2)
pctx skill get ui-design --ref cinematic-3d          # foundations | archetypes | motion-and-scroll | cinematic-3d | checklists
```

Skill embutida disponível: **`ui-design`** (ativada somente para tarefas de UI, design visual, front-end, landing pages, dashboards, apps mobile, design systems ou animações).

## Licença
MIT
