# Gramática de Motion & Scroll (Camada 2 — `motion-and-scroll`)

---

## 1. Gramática de Motion

- **Proibido `linear`** ou trocas instantâneas secas em UI.
- **Interações funcionais:** `ease-out` rápido (`150ms–300ms`) para sensação de resposta imediata.
- **Interações táteis** (abas, morphing, popovers, drag, sliders): física de mola (*springs*).
- **Stack recomendada:**
  - **Motion (`motion` / `framer-motion`)** para UI interativa e `layoutId`.
  - **GSAP (`ScrollTrigger`)** para scrollytelling em landing pages.
- **Acessibilidade obrigatória:** respeitar `@media (prefers-reduced-motion: reduce)` substituindo molas/deslocamentos por fade sutil.

---

## 2. Catálogo de 10 Micro-interações Táteis

Aplicar seletivamente apenas onde resolvem uma necessidade real de UX:

1. ***Squash & Stretch*** — botão/seletor elástico no trajeto.
2. ***Hold-to-Confirm*** — pressão contínua com preenchimento progressivo para ações destrutivas; soltar antes reverte.
3. ***Magnetic CTA*** — atração sutil ao cursor na proximidade.
4. ***Elastic Pill Tab*** — borda frontal avança antes da traseira com atraso elástico.
5. ***Shimmer-to-Content*** — skeleton com varredura luminosa dissolvendo no conteúdo real.
6. ***Morphing Button*** — CTA comprime em progresso/spinner e retorna como checkmark.
7. ***Origin-Aware Popover*** — menus escalam a partir do `transform-origin` exato do botão gatilho.
8. ***Expanding Search Pill*** — lupa expande organicamente em input.
9. ***Inertia Tooltip*** — tooltip de slider inclina proporcionalmente à velocidade/direção do arraste.
10. ***Liquid Fill*** — reações/favoritos preenchem com ondulação fluida.

---

## 3. Técnica de Implementação — *Elastic Pill* sem Deformação

Para menus laterais e abas, **evite `scaleX`/`scaleY`** (que distorcem textos e ícones internos). Anime a pílula ativa via `clip-path`:

```css
clip-path: inset(top right bottom left round 14px);
```

Com avanço assíncrono entre a borda frontal (*leading edge*) e a borda traseira (*trailing edge*, ~`0.55s`), garantindo deformação elástica natural sem distorcer o conteúdo interno.

---

## 4. Catálogo de 8 Padrões de Scroll

Usar no máximo **2–3 padrões por página** para manter coerência visual e performance:

1. **`Zoom out`** — hero recua revelando o conteúdo.
2. **`Blur in`** — entrada progressiva em foco.
3. **`Snap`** — `scroll-snap-type: y mandatory` para narrativas full-screen.
4. **`Stacking`** — cards `position: sticky` empilhando.
5. **`Shrink header`** — cabeçalho grande compacta ao rolar.
6. **`Tilt in`** — entrada em leve perspectiva 3D até assentar.
7. **`Count up`** — animação numérica `tabular-nums` **1 única vez** ao entrar na viewport.
8. **`Mask reveal`** — revelação via `clip-path` ou `overflow: hidden`.

---

## 5. Blindagem Matemática de Animações (Obrigatória)

Todo `count-up`, interpolação de progresso ou tween customizado via `requestAnimationFrame` deve obrigatoriamente:

1. **Inicializar `startTime` dentro do primeiro callback do `rAF`** — **nunca** misturar `performance.now()` externo com o timestamp recebido pelo callback do `rAF` (isso gera `elapsed < 0` e explode números negativos gigantes!).
2. **Aplicar `clamp(0, 1)` estrito antes de qualquer easing:**
   ```js
   const t = Math.min(1, Math.max(0, elapsed / duration));
   const eased = 1 - Math.pow(1 - t, 3);
   ```
3. **Escrever exatamente o valor final formatado** (`data-final-value`) ao atingir `t === 1` e disparar a animação **1 única vez** por entrada na viewport.
