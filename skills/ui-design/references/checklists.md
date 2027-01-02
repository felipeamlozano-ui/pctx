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
