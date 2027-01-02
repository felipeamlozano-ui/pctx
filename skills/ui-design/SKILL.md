---
name: ui-design
description: Professional UI/UX design system, visual archetypes, tactile motion/scroll grammar, Zero AI Slop protocol, and accessibility checklists. Load selectively on demand for UI, front-end, landing pages, dashboards, mobile apps, design systems, or animations.
---

# UI/UX Design Skill (Progressive Disclosure — Camada 1)

Use esta skill sempre que a tarefa envolver UI, design visual, front-end, landing pages, dashboards, apps mobile, design systems ou animações.

---

## 1. Fluxo Obrigatório em 2 Fases (Nunca Pular)

### Fase 1 — Contrato Visual (`DESIGN.md` / Tokens antes de codar)

Antes de escrever qualquer componente, layout ou tela, defina explicitamente:

1. **Objetivo principal da tela** e o **único dado ou ação mais importante** que o usuário precisa ler em **1 segundo**.
2. **Seletor de Tier de Produção (declarar explicitamente no `DESIGN.md`):**
   - **Tier 1 — Functional Precision:** Dashboards, painéis internos, CRMs e ferramentas diárias (rápido, denso, zero peso 3D desnecessário).
   - **Tier 2 — Editorial Scrollytelling:** Landing pages SaaS, portfólios e sites de marca com *smooth scroll*, seções pinadas, tipografia cinética e profundidade em camadas.
   - **Tier 3 — Cinematic 3D / Flagship:** Sites de lançamento, vitrines de produto físico/hardware, e-commerce de impacto e experiências autorais — palco com renders de estúdio ou cena sincronizada ao scroll, tipografia monumental atrás do sujeito e transições de cena.
   - **Modo Híbrido (recomendado para produtos com plataforma):** Combinar **Tier 3** no Hero/Vitrine de Produto com **Tier 1** nas seções funcionais/dashboard da mesma página, mantendo transição visual coesa entre palco cinematográfico e área de precisão.
3. **Geometria de palco & alternância de atmosferas (obrigatório em Tier 2/3/Híbrido):** declarar explicitamente se cada capítulo usa **Palco Central** ou **Palco Split 50/50** (sem colisão entre copy e protagonista) e planejar a **alternância de atmosferas entre capítulos** (evitando páginas inteiras em uma única coluna monocromática monótona).
4. **Fonte de ativos (*Studio Asset Pipeline*, obrigatório em Tier 2/3/Híbrido):** declarar antes de codar a origem real dos assets seguindo `references/cinematic-3d.md` — assets do usuário, **renders fotorrealistas gerados sob demanda com Nano Banana 3** (ou a ferramenta de geração de imagens disponível no ambiente), `<canvas>` scrub ou WebGL abstrato.
5. **Arquétipo visual escolhido** (1 único arquétipo coerente com o domínio — consulte `references/archetypes.md`).
6. **Tokens exatos em CSS Variables**:
   - Superfícies: canvas, primária, secundária e elevada.
   - Bordas: sutil, padrão e foco/ativa.
   - Texto: primário, secundário e muted.
   - Cor de destaque única (10% — reservada ao CTA principal e estados ativos críticos).
   - Cores semânticas de estado: sucesso, alerta, erro e informação.
7. **Escala tipográfica** (máximo de **4 tamanhos** por tela), **escala de espaçamento** (`8 / 16 / 24px`), **raios concêntricos** (`R_externo = R_interno + padding`) e **estratégia de motion/scroll**.

### Fase 2 — Implementação Estrita

Todo código gerado deve:
- Consumir **exclusivamente** os tokens declarados na Fase 1 (sem cores ou medidas mágicas soltas).
- Implementar todos os estados obrigatórios: `default`, `hover`, `active`, `focus-visible`, `loading`, `empty` e `error`.

---

## 2. Leis Numéricas Inegociáveis

### Espaçamento — 5 Regras Fixas

1. **Escala estrita de 3 valores base:** `8px`, `16px`, `24px` (múltiplos de `8`; **proibido** usar valores arbitrários soltos como `7px`, `11px`, `19px`, `27px`).
2. **Proximidade:** `8px` entre elementos do mesmo grupo; `24px` entre grupos distintos.
3. **Alinhamento:** `1` única margem lateral horizontal consistente por tela.
4. **Cards:** padding igual nos 4 lados (`16px` no mobile; `20px–24px` no desktop).
5. **Espaço para polegar (mobile):** altura mínima de `48px` em botões interativos e abas/pílulas segmentadas no mobile (exceção: ícones compactos isolados com mínimo de `44x44px`), com no mínimo `8px` de gap entre alvos adjacentes.

### Tipografia Disciplinada

- Máximo de **4 tamanhos de fonte** por tela (inclusive rótulos de gráficos/diagramas em SVG inline — reuse sempre o token de micro-rótulo em vez de `9px`/`10px`/`11px`/`13px` soltos):
  1. Display / KPI
  2. Título de Seção
  3. Corpo
  4. Micro-rótulo / Caption
- Usar **`font-variant-numeric: tabular-nums`** em todos os números, preços, contadores e KPIs.

### Regra de Cor 60 / 30 / 10

- **`60%`** fundo/superfície dominante.
- **`30%`** cor secundária estrutural / contraste.
- **`10%`** cor de destaque vibrante reservada **exclusivamente** ao CTA principal e estados ativos críticos.

---

## 3. Protocolo Anti-Genérico ("Zero AI Slop")

- **Tipografia:** Proibido usar `Inter`, `Roboto` ou `Arial` como escolha padrão preguiçosa. Sempre definir um par intencional:
  - Display / Títulos: ex. `Plus Jakarta Sans`, `Instrument Serif`, `Syne`, `Satoshi`, `Geist`, `Cabinet Grotesk`.
  - Corpo legível + Mono (`JetBrains Mono`, `Geist Mono`) para métricas e dados técnicos.
- **Cores:** Proibido gradiente genérico roxo-para-azul sobre fundo branco.
- **Layouts:** Proibido gerar automaticamente "Hero centralizado + 1 CTA + 3 cards idênticos com ícone". Proibido repetir exatamente o mesmo `border-radius: 16px`, mesmo `padding: 24px` e mesma `box-shadow` em todos os blocos — hierarquia nasce de contraste e variação intencional.
- **Conteúdo:** Proibido copy genérica vazia ("Construa o futuro do trabalho", "Sua plataforma tudo-em-um"). Usar dados realistas (títulos longos, números quebrados, datas reais).
- **Regra *Asset-First*:** Quando o projeto/usuário fornecer fotos, imagens de produto ou identidade real, construir a paleta, os recortes em camadas (tipografia display atrás do objeto/produto) e o hero ao redor desses assets reais em vez de substituí-los por ícones genéricos.
- **Proibido Fake-3D Procedural de Produto:** Nunca modelar produtos físicos, hardware, embalagens, alimentos ou dispositivos com primitivas geométricas Three.js (`BoxGeometry`, `CylinderGeometry`, `SphereGeometry`) nem com retângulos SVG desenhados à mão.
- **Studio Asset Pipeline obrigatório (Tier 2, Tier 3 e Híbrido):** Antes de codar, declarar na Fase 1 (`DESIGN.md`) a fonte real de assets seguindo `references/cinematic-3d.md`, incluindo **gerar renders fotorrealistas sob demanda com Nano Banana 3** (ou a ferramenta de geração de imagens disponível no ambiente) quando o usuário não fornecer fotos ou modelos `.glb`.

---

## 4. Tabela de Roteamento — Camada 2 (Carregar Seletivamente)

Carregue apenas os módulos necessários para a interface atual via `pctx skill get ui-design --ref <modulo>` ou `pctx_skill(action="get", id="ui-design", ref="<modulo>")`:

| Módulo (`ref`) | Arquivo | Quando carregar |
| :--- | :--- | :--- |
| `foundations` | `references/foundations.md` | Refinamento visual em 6 camadas, paletas validadas, tipografia, raios concêntricos e composição *Asset-First*. |
| `archetypes` | `references/archetypes.md` | Escolher o arquétipo visual do domínio do projeto (8 arquétipos). |
| `motion-and-scroll` | `references/motion-and-scroll.md` | Micro-interações táteis, física de molas, *Elastic Pill*, padrões de scroll e blindagem matemática (`rAF`/`clamp`). |
| `cinematic-3d` | `references/cinematic-3d.md` | **Obrigatório** para projetos **Tier 2**, **Tier 3** ou **Modo Híbrido**: *Studio Asset Pipeline* (Nano Banana 3), zonas seguras sem colisão (Central / Split 50/50), alternância de atmosferas e tipografia cinética. |
| `checklists` | `references/checklists.md` | Antes de finalizar qualquer tela: WCAG AA, contraste, responsividade, `prefers-reduced-motion`, zero fake-3D, zero colisão e testes de estresse. |
