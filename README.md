# `pctx` v2.1 — Motor de Contexto Persistente, Memória e Integração Obsidian

`pctx` é um motor em **Rust** de contexto persistente, economia de tokens e memória multi-projeto, construído sobre **SQLite WAL + FTS5 + `tree-sitter` + `blake3` + `pulldown-cmark` + `serde_yaml`**, integrado ao **Obsidian Vault** como fonte da verdade auditável por humanos.

---

## Visão Geral

- **Memória & Símbolos Locais (`.pctx/brain.db`):** indexação incremental por AST (`tree-sitter`) e hash `blake3`, busca lexical separada (memórias episódicas vs. símbolos de código) via SQLite FTS5 e filtro estrito de `Hot files` à raiz do workspace atual.
- **Obsidian como Fonte da Verdade (`~/PctxVault`):** regras, contexto de projeto, papéis (*roles*), quadros de tarefas (`tasks.md`), *handoffs* e *skills* vivem em Markdown versionável e editável no Obsidian, sincronizados para o índice local.
- **Zero Vazamento entre Projetos:** isolamento estrito por `project:<slug>` e `role:<cargo>` mesmo quando múltiplos repositórios compartilham o mesmo Vault.
- **Servidor MCP Compacto (`--profile minimal`):** expõe 7 tools *lazy* com baixo consumo de schema para o cliente LLM.

---

## Arquitetura & Isolamento (`user_version = 3`)

### Topologia do Vault (`~/PctxVault`)

```text
~/PctxVault/
├── 00_global/                          # Regras, ferramentas e memória globais (scope = 'global')
├── 01_projects/
│   └── <slug>/
│       └── roles/
│           └── <cargo>/
│               ├── brief.md            # Missão, diretrizes e escopo do papel
│               ├── tasks.md            # Quadro de tarefas (- [ ] / - [x]) com CAS
│               └── handoff.md          # Último checkpoint de passagem de bastão
└── 02_skills/
    └── <skill-id>/
        ├── SKILL.md                    # Frontmatter YAML (triggers, tags) + workflow
        └── _assets/                    # Scripts e templates relativos à skill
```

No workspace do projeto, o mapeamento opcional `<WORKSPACE>/.pctx/projects.json` (ou detecção automática do diretório/git) resolve o `<slug>` do projeto sem acoplamento manual.

### Filtro Rígido por Escopo & CAS Atômico

- **Isolamento SQLite (`user_version = 3`):** toda consulta de contexto, *briefing* ou busca no Vault aplica filtro estrito:
  ```sql
  scope IN ('global', 'project:<slug>', 'project:<slug>:role:<cargo>')
  ```
- **Escrita Atômica com CAS (`line_hash`):** `pctx_task_update` calcula o hash da linha alvo antes de alternar `- [ ]` / `- [x]` em `tasks.md` e grava via arquivo temporário + *rename* atômico, recusando sobrescrever edições concorrentes feitas manualmente no Obsidian.

---

## Referência CLI

| Comando | Descrição |
| :--- | :--- |
| `pctx --workspace <WORKSPACE> sync` | Sincroniza `~/PctxVault` para o SQLite local (`.pctx/brain.db`) de forma incremental. |
| `pctx --workspace <WORKSPACE> brief --role <cargo>` | Imprime o *briefing* compacto isolado para o projeto e `<cargo>` atuais. |
| `pctx --workspace <WORKSPACE> checkpoint --role <cargo> --summary "..."` | Grava checkpoint de sessão no `handoff.md` do papel e no banco local. |
| `pctx --workspace <WORKSPACE> recall "<query>"` | Busca híbrida FTS5 em memórias, símbolos AST ou notas do Vault. |
| `pctx hook session-start --workspace <WORKSPACE> --sync-vault` | Hook de início de sessão: sincroniza o Vault e injeta `[pctx brief]` + `[pctx brain]`. |
| `pctx hook stop --workspace <WORKSPACE>` | Hook de encerramento: persiste o *handoff* automático da sessão. |
| `pctx serve-mcp --profile minimal` | Inicia o servidor MCP JSON-RPC 2.0 via `stdio` com as 7 tools *lazy*. |

---

## Referência MCP (7 tools *lazy*)

| Tool | Propósito | Parâmetros Principais |
| :--- | :--- | :--- |
| `pctx_recall` | Busca FTS5 em memórias episódicas, símbolos AST ou Vault | `query`, `workspace`, `kind?`, `project?`, `role?`, `limit?` |
| `pctx_remember` | Persiste decisão, bugfix, arquitetura ou convenção com *staleness* | `category`, `title`, `summary`, `workspace`, `related_files?` |
| `pctx_skill_match` | Roteia um prompt para as top-k skills do Vault (`full=true` para corpo) | `prompt`, `workspace`, `k?`, `full?` |
| `pctx_skill_get` | Carrega o Markdown completo e `assets_dir` de uma skill pelo ID | `id`, `workspace` |
| `pctx_board` | Lê tarefas abertas/concluídas do `tasks.md` isolado por `role` | `workspace`, `role?`, `include_done?` |
| `pctx_task_update` | Alterna `- [ ]` / `- [x]` em `tasks.md` com verificação CAS | `workspace`, `role`, `task_id`, `done` |
| `pctx_handoff` | Persiste checkpoint em `handoff.md` ou compila snapshot de passagem | `workspace`, `role?`, `summary?`, `next_step?`, `max_tokens?` |

---

## Benchmarks Reais (`v2.1`)

| Métrica | Resultado Medido |
| :--- | :--- |
| `hook session-start --sync-vault` (p50 / p95) | **~49–51 ms** |
| `sync` incremental interno do Vault | **~9 ms** |
| Recall@3 no roteamento de skills (`02_skills/`) | **95%** |
| Vazamentos de escopo entre projetos/papéis | **0** |
| Suíte de testes (`cargo test`) | **67/67 passando** *(base v2.1: 66/66 + filtro `Hot files`)* |

---

## Quickstart & Instalação

### 1. Build e Instalação (Windows PowerShell)

```powershell
git clone https://github.com/felipeamlozano-ui/pctx.git
cd pctx
.\install.ps1
```

Ou manualmente em qualquer plataforma via Cargo:

```bash
cargo build --release
```

O `install.ps1` compila em `--release` e instala o binário em `~/.gemini/bin/pctx.exe`.

### 2. Configuração MCP (`mcp_config.json`)

```json
{
  "mcpServers": {
    "pctx": {
      "command": "pctx",
      "args": ["serve-mcp", "--profile", "minimal"]
    }
  }
}
```

### 3. Configuração de Hooks (`hooks.json`)

```json
{
  "SessionStart": [
    {
      "matcher": "",
      "hooks": [
        {
          "type": "command",
          "command": "pctx hook session-start --workspace <WORKSPACE> --sync-vault"
        }
      ]
    }
  ],
  "Stop": [
    {
      "matcher": "",
      "hooks": [
        {
          "type": "command",
          "command": "pctx hook stop --workspace <WORKSPACE>"
        }
      ]
    }
  ]
}
```
