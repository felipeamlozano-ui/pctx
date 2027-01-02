# Checklists de Qualidade UI/UX (Camada 2 — `checklists`)

Verificação obrigatória antes de finalizar e entregar qualquer interface:

---

## 1. Contraste WCAG AA

- [ ] Texto normal com contraste mínimo de **`4.5:1`**.
- [ ] Texto grande/negrito com contraste mínimo de **`3:1`**.
- [ ] Atenção redobrada em superfícies *Glass* (`backdrop-filter`) — garantir legibilidade sobre qualquer fundo.
- [ ] Cor nunca é o único indicador de estado (combinar com ícone, rótulo ou forma).

## 2. Mobile & Touch

- [ ] Altura mínima de **`48px`** em botões interativos e abas/pílulas segmentadas no mobile (`44x44px` mínimo apenas para botões compactos só de ícone).
- [ ] Mínimo de **`8px`** de gap entre botões/alvos adjacentes.
- [ ] Layout testado em **`360px`** de largura sem overflow horizontal.
- [ ] Padding consistente nos cards (`16px` mobile; `20px–24px` desktop) e 1 única margem lateral.

## 3. Acessibilidade & Preferências do Sistema

- [ ] `:focus-visible` claro e visível em **todos** os elementos interativos.
- [ ] Suporte obrigatório a `@media (prefers-reduced-motion: reduce)` substituindo molas e deslocamentos por fade sutil.
- [ ] Fallback de opacidade/contraste para transparência reduzida (`prefers-reduced-transparency` / navegadores sem `backdrop-filter`).
- [ ] Navegação por teclado funcional (especialmente em modais, menus e arquétipo *Dark-First Precision*).

## 4. Teste de Estresse & Estados de Borda

- [ ] Strings longas tratadas com truncamento ou wrap limpo (sem quebrar cards ou empurrar CTAs para fora).
- [ ] Números grandes e quebrados alinhados com `font-variant-numeric: tabular-nums`.
- [ ] Dados realistas (sem "Lorem ipsum" ou copy genérica vazia).
- [ ] Todos os estados obrigatórios implementados e revisados: `default`, `hover`, `active`, `focus-visible`, `loading`, `empty` e `error`.

## 5. Verificação de Leis Numéricas

- [ ] Espaçamentos seguem múltiplos de `8` (`8 / 16 / 24px`).
- [ ] Máximo de **4 tamanhos de fonte** por tela.
- [ ] Proporção de cor **60 / 30 / 10** respeitada (destaque reservado ao CTA e estados ativos críticos).
- [ ] Raios concêntricos aplicados (`R_externo = R_interno + padding`).

## 6. Verificação Tier 2 / Tier 3 & QA Visual

- [ ] **Zero Fake-3D Procedural:** ausência total de `BoxGeometry`/`CylinderGeometry`/`SphereGeometry` ou SVG primitivo simulando produto físico (uso de assets reais, renders gerados via Nano Banana 3/gerador de imagem, vídeo scrub ou WebGL abstrato coerente).
- [ ] **Zero Colisão (Bounding Box Audit):** em `0%`, `25%`, `50%`, `75%` e `100%` do scroll (desktop e mobile), nenhum título, parágrafo, CTA ou card sobrepõe o protagonista, outro capítulo ou hotspots. Definir `scroll-margin-top` em todas as âncoras de seção para que headers fixos/sticky nunca cortem headlines ao navegar, e garantir `min-height: 48px` também em toggles secundários, abas e steppers no mobile.
- [ ] **Zero Extrapolação Numérica:** amostrar todos os `count-up` durante e após a animação garantindo valores sempre dentro de `[0, target]` (`startTime` inicializado dentro do `rAF` + `clamp(0, 1)`).
- [ ] **Ritmo Visual Real:** alternância real de atmosfera/contraste entre capítulos (não uma coluna preta uniforme) e tipografia monumental de fundo visível (`12%–22%` de opacidade em fundos escuros).
- [ ] **Guardrails de Performance & Fallback:** `pixelRatio <= 2`, pausa de RAF via `IntersectionObserver`, `dispose()` ao desmontar, fallback de WebGL e respeito a `@media (prefers-reduced-motion: reduce)`.
- [ ] **Mobile (`360px`):** visual empilhado acima da copy, sem corte do produto e `min-height: 48px` em botões e abas segmentadas.
