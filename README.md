# `pctx` — Núcleo de Otimização de Contexto, Economia de Tokens e Inspeção em Tempo Real

`pctx` é um motor em **Rust** projetado para **reduzir drasticamente o consumo de tokens** ao enviar contexto de repositórios para LLMs, preservando a precisão arquitetural, protegendo segredos/entidades sensíveis (`@E1@`, `@E2@`, ...) e oferecendo um **Painel de Inspeção Web em tempo real** além de um servidor **MCP (JSON-RPC 2.0)** nativo.

> Nos benchmarks reais sobre o repositório `TupiLingo-Project` (774 arquivos, 16,65 MB), o `pctx` alcançou **99,96% de economia de contexto** (`166.484.325 B -> 59.582 B` em 10 prompts) com latência média de **139,6 ms** em `--release`.

---

## Sumário

1. [Arquitetura do Pipeline](#arquitetura-do-pipeline)
2. [Formulação Matemática Avançada](#formulação-matemática-avançada)
3. [Instalação Simplificada (1 Comando)](#instalação-simplificada-1-comando)
4. [Prompt Pronto para Agentes de IA](#prompt-pronto-para-agentes-de-ia)
5. [Uso Rápido: CLI, Painel Web e MCP](#uso-rápido-cli-painel-web-e-mcp)
6. [Resultados de Benchmark e Suíte de Testes](#resultados-de-benchmark-e-suíte-de-testes)
7. [Estrutura do Repositório](#estrutura-do-repositório)

---

## Arquitetura do Pipeline

```mermaid
flowchart LR
    P0["Prompt Bruto P0"] --> N["1. NormalizeStage\n(filler + dedup + @@P@@)"]
    N --> D["2. DeentityStage\n(segredos -> @Ek@)"]
    D --> A["3. ArtifactizeStage\n(binarios via goblin)"]
    A --> S["4. ScopeStage / ContractStage\n(perfil strict ou economy)"]
    S --> W["5. WalkBuilder::build_parallel()\n+ Cache RAM (mtime+len)"]
    W --> G["6. Greedy Budget Pack\n(budget_bytes = 6144 B)"]
    G --> OUT["PreparedPackage\n+ runs/metrics.jsonl"]
```

- **Compilação de Prompt**: remove expressões de preenchimento configuráveis (`rules/filler.toml`), deduplica linhas repetidas mantendo blocos protegidos (`` `código` ``, caminhos, URLs) e aplica contratos de resposta concisa (`ContractStage`).
- **Desentificação Reversível**: substitui chaves de API, tokens, e-mails e padrões definidos em `rules/entities.toml` por placeholders `@E1@`, `@E2@`, ..., restauráveis via `pctx_restore`.
- **Indexação Paralela & Cache Incremental**: percorre o repositório respeitando `.gitignore`, extrai símbolos (`fn`, `struct`, `class`, `def`, `interface`, cabeçalhos Markdown) com regex estáticas (`OnceLock`) e armazena metadados em RAM por `(path, mtime_ns, byte_len)`.
- **Expansão Sob Demanda (`pctx_expand`)**: em vez de enviar arquivos inteiros, envia um índice compacto com linha exata (`@L42`) e permite expandir apenas trechos `[start_line, start_line + max_lines]`.

---

## Formulação Matemática Avançada

### 1. Extração de Termos e Pontuação de Relevância

Seja $\mathcal{F}$ o conjunto de arquivos de texto elegíveis no repositório respeitando `.gitignore`, e seja $P'$ o prompt após os estágios de compilação (`NormalizeStage` $\circ$ `DeentityStage` $\circ$ $\dots$). Definimos o conjunto de termos de consulta normalizados com comprimento mínimo $3$:

$$Q(P') = \left\{ \operatorname{lower}(w) \;\middle|\; w \in \operatorname{split}_{\neg\text{alnum}\_\text{underscore}}(P'),\; |w| \ge 3 \right\}$$

Para cada arquivo $f \in \mathcal{F}$, com caminho relativo $\text{path}(f)$ e conteúdo textual $\text{body}(f)$, a função de relevância $S(f, Q)$ atribui peso $5\times$ maior à correspondência no caminho do arquivo do que no corpo, usando busca ASCII case-insensitive *zero-allocation*:

$$S(f, Q) = \sum_{t \in Q} \left( 10 \cdot \mathbb{I}\!\left[t \sqsubseteq_{\text{icase}} \text{path}(f)\right] + 2 \cdot \mathbb{I}\!\left[t \sqsubseteq_{\text{icase}} \text{body}(f)\right] \right)$$

onde $\mathbb{I}[\cdot] \in \{0, 1\}$ é a função indicadora. Apenas arquivos com $S(f, Q) > 0$ ou conjunto não vazio de símbolos extraídos $\Sigma(f) \neq \emptyset$ entram no conjunto candidato $\mathcal{F}_{\text{cand}}$.

---

### 2. Empacotamento Guloso sob Orçamento Rígido (0/1 Knapsack com Restrição de Bytes)

Ordene $\mathcal{F}_{\text{cand}}$ pela chave lexicográfica composta $(-S(f, Q),\; \text{path}(f))$, produzindo a sequência determinística $(f_0, f_1, \dots, f_{m-1})$. Para cada $f_i$, seja $\ell(f_i)$ a linha de índice formatada (`[#i] path (bytesB): sym1, ...`) com custo em bytes $c_i = |\ell(f_i)| + 1$.

Dado o orçamento máximo $B_{\max} = \text{budget\_bytes}$ (padrão $6144\text{ B}$), o empacotador resolve a seleção sequencial sob capacidade residual:

$$I^* = \left\{ f_k \in \mathcal{F}_{\text{cand}} \;\middle|\; |P'| + \sum_{j=0}^{k} c_j \le B_{\max} \right\}$$

garantindo o invariante absoluto de orçamento:

$$\text{package\_bytes} = |P'| + |C(I^*)| \le B_{\max} \quad (\text{quando } |P'| \le B_{\max})$$

---

### 3. Taxa de Economia de Contexto e Ganho Estimado de Tokens

Sejam $B_{\text{repo}} = \sum_{f \in \mathcal{F}} |f|$ o tamanho total do repositório indexado e $B_{\text{base}} = B_{\text{repo}} + |P_0|$ a linha de base sem otimização. A fração de compressão $\eta$ e a economia estimada de tokens $\Delta\tau$ (aproximação padrão de $4\text{ bytes/token}$) são:

$$\eta = \left(1 - \frac{|P'| + |C(I^*)|}{B_{\text{repo}} + |P_0|}\right) \times 100\%, \qquad \Delta\tau \approx \left\lfloor \frac{(B_{\text{repo}} + |P_0|) - (|P'| + |C(I^*)|)}{4} \right\rfloor$$

---

### 4. Bijeção de Desentificação Determinística ($\Phi / \Phi^{-1}$)

O estágio `DeentityStage` define uma transformação injetiva parametrizada pelo conjunto de regexes $R = \{r_1, \dots, r_q\}$ de `rules/entities.toml`, construindo um mapa bijetivo $\mathcal{M}: \{@E_1@, \dots, @E_k@\} \leftrightarrow V_{\text{sensível}}$:

$$\Phi_R(x) = \big(\tilde{x},\; \mathcal{M}\big), \qquad \Phi^{-1}\!\big(\tilde{x},\; \mathcal{M}\big) = x$$

onde ocorrências repetidas do mesmo valor sensível $v$ reutilizam o mesmo identificador $@E_j@$, preservando idempotência ($\Phi_R(\tilde{x}) = (\tilde{x}, \emptyset)$) e reversibilidade exata após a resposta do modelo.

---

### 5. Modelo de Latência Paralela com Cache Incremental em RAM

Com `WalkBuilder::build_parallel()` sobre $p$ threads e cache incremental chaveado por $(\text{path}, \text{mtime}_{\text{ns}}, \text{byte\_len})$, o tempo esperado por chamada `prepare` é:

$$T_{\text{prepare}} = T_{\text{compile}}(P_0) + \frac{1}{p}\sum_{f \in \mathcal{F}} \Big[ \mathbb{I}_{\text{hit}}(f)\cdot T_{\text{mem}} + \big(1 - \mathbb{I}_{\text{hit}}(f)\big)\cdot\big(T_{\text{I/O}}(f) + T_{\text{sym}}(f)\big) \Big] + T_{\text{sort}}(m \log m)$$

onde $T_{\text{sym}}(f)$ usa regexes pré-compiladas em `OnceLock`, eliminando $O(|\mathcal{F}|)$ compilações de autômatos finitos determinísticos/NFA e eliminando alocações `to_lowercase()` em $O(B_{\text{repo}})$ por chamada.

---

## Instalação Simplificada (1 Comando)

Pré-requisitos: **Rust/Cargo** ([rustup.rs](https://rustup.rs/)) e **Git**.

### Windows (PowerShell)
```powershell
irm https://raw.githubusercontent.com/felipeamlozano-ui/pctx/main/install.ps1 | iex
```

### Linux / macOS (Bash)
```bash
curl -fsSL https://raw.githubusercontent.com/felipeamlozano-ui/pctx/main/install.sh | bash
```

O instalador clona o repositório em `~/.pctx/src`, compila o binário `--release` com `opt-level = 3` e `lto = "thin"`, instala `pctx` em `~/.pctx/bin`, copia as regras padrão (`rules/`) e instala a skill `pctx-economy` em `~/.gemini/antigravity/skills/pctx-economy`.

---

## Prompt Pronto para Agentes de IA

Copie e cole este prompt diretamente no seu agente (Antigravity, Claude Code, Cursor, etc.) para instalar e configurar tudo automaticamente:

```text
Instale o otimizador de contexto `pctx` a partir de https://github.com/felipeamlozano-ui/pctx:
1. Clone o repositorio em ~/.pctx/src (ou atualize se ja existir) e compile com `cargo build --release`.
2. Copie o binario para ~/.pctx/bin e adicione ao PATH.
3. Instale a skill `skills/pctx-economy` em ~/.gemini/antigravity/skills/pctx-economy.
4. Configure o servidor MCP apontando para `pctx --workspace <WORKSPACE_ATUAL> serve-mcp`.
5. Valide rodando `pctx --workspace <WORKSPACE_ATUAL> prepare "Resumo da arquitetura"` e informe a URL do painel web (`pctx --workspace <WORKSPACE_ATUAL> panel --port 7878`).
```

---

## Uso Rápido: CLI, Painel Web e MCP

```powershell
# 1. Preparar contexto otimizado em JSON
pctx --workspace C:\seu\projeto prepare "Onde fica a autenticacao JWT?"

# 2. Expandir apenas um trecho específico de um arquivo (economizando tokens)
pctx --workspace C:\seu\projeto expand src/auth.rs --start 1 --lines 40

# 3. Abrir o Painel de Inspeção Web em tempo real (http://127.0.0.1:7878)
pctx --workspace C:\seu\projeto panel --port 7878

# 4. Rodar como servidor MCP via stdio (pctx_prepare, pctx_expand, pctx_restore)
pctx --workspace C:\seu\projeto serve-mcp
```

---

## Resultados de Benchmark e Suíte de Testes

### Benchmark Real: `TupiLingo-Project` (774 arquivos, 16,65 MB, 10 prompts)

| Métrica | Antes (Debug Sequencial) | Depois (`--release` + Paralelo + Cache) | Ganho |
| :--- | :---: | :---: | :---: |
| Latência média por `prepare` | ~1.700 ms | **139,6 ms** (steady-state ~90–105 ms) | **12,2x mais rápido** |
| Bytes de linha de base (10 runs) | 166.484.377 B | 166.484.325 B | — |
| Bytes enviados ao modelo | 60.864 B | **59.582 B** | **99,96% de economia** |
| Tokens estimados economizados | ~41,60 M | **~41,60 M** | Economia preservada |

### Suíte Automatizada (`cargo test --all-targets`: 35/35 passando)

- **3 testes unitários** (`src/lib.rs`): roundtrip de desentificação/restauração, idempotência do compilador e redução de contexto.
- **10 testes de economia** (`tests/economy_suite.rs`): remoção de filler PT/EN, mascaramento de segredos, respeito rigoroso a `budget_bytes`, extração multi-linguagem, `expand_file`, perfil `strict` vs `economy`, `ArtifactizeStage` e telemetria `metrics.jsonl`.
- **22 testes de estresse pesado** (`tests/heavy_stress.rs`):
  - `h01`: 1.000 arquivos (12,24 MB) compactados para **6.067 B (99,95%)** em **118 ms** (debug; antes 1.775 ms).
  - `h04`: 20 threads concorrentes em `prepare` + `log_metric` com **20/20 linhas válidas** em `metrics.jsonl`.
  - `h05`: prompt de 50 KB com blocos protegidos entre crases deduplicado para `< 1.000 B`.
  - `h21`: 300 arquivos × 10 execuções com média de **20,3 ms** (debug; antes 417,0 ms).

---

## Estrutura do Repositório

```text
pctx/
├── Cargo.toml                  # Dependencias e perfil [profile.release] (opt-level=3, thin LTO)
├── install.ps1                 # Instalador 1-comando para Windows PowerShell
├── install.sh                  # Instalador 1-comando para Linux/macOS
├── rules/
│   ├── entities.toml           # Padroes de segredos/entidades (@Ek@)
│   ├── filler.toml             # Frases de preenchimento PT/EN
│   └── profiles.toml           # Perfis (economy, strict) e budget_bytes
├── skills/pctx-economy/        # Skill pronta para integracao com agentes
├── src/
│   ├── main.rs / lib.rs        # CLI e exportacoes do nucleo
│   ├── compiler.rs             # Executor sequencial de estagios
│   ├── types.rs                # Intent, Manifest, ProfileConfig, RunMetric
│   ├── context/mod.rs          # Walk paralelo, cache RAM, scoring, budget pack, metricas
│   ├── mcp.rs                  # Servidor MCP JSON-RPC 2.0 (stdio)
│   ├── web.rs                  # Painel de Inspecao Web Axum (API + Dashboard)
│   └── stages/                 # normalize, deentity, artifactize, scope, contract, restore
└── tests/
    ├── economy_suite.rs        # 10 testes de economia e integracao
    └── heavy_stress.rs         # 22 testes pesados de escala e concorrencia
```
