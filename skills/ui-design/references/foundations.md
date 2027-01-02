# UI Design Foundations (Camada 2 — `foundations`)

---

## 1. Pipeline de Refinamento Visual em 6 Camadas

Substitui comandos vagos como "deixe moderno" por uma sequência determinística de refinamento:

1. **Hierarquia primeiro:** destaque absoluto ao dado ou ação principal da tela (o usuário deve entender o foco em 1 segundo).
2. **Grid de 8 pontos:** aplicar `8 / 16 / 24px` + `1` única margem lateral horizontal consistente.
3. **Corte tipográfico:** reduzir para no máximo **4 tamanhos** de fonte por tela (Display/KPI, Título de Seção, Corpo, Micro-rótulo/Caption) e ativar `tabular-nums` nos números.
4. **Profundidade *Full-Bleed*:** quando aplicável, usar fotografia real, mapa ou asset recortado em camadas com tipografia monumental atrás do sujeito.
5. **Camadas translúcidas (*Layered Glass*):** flutuar painéis de detalhe com `backdrop-filter` e borda especular `1px` semitransparente (sem comprometer legibilidade).
6. **Iluminação ambiente (*Ambient Light*):** gradiente radial sutil alinhado à paleta dominante para dar profundidade sem poluir o conteúdo.

---

## 2. Raios de Borda Concêntricos

Use sempre a fórmula:

```text
R_externo = R_interno + padding
```

Evita bordas internas visualmente desalinhadas ou "amassadas" dentro de cards, modais e botões.

Exemplo:
- Elemento interno com `border-radius: 8px` + container com `padding: 16px` → container externo com `border-radius: 24px`.
- Botão interno com `border-radius: 6px` + barra com `padding: 6px` → barra externa com `border-radius: 12px`.

---

## 3. Paletas 60 / 30 / 10 Validadas como Referência

| Perfil | 60% Dominante | 30% Secundária / Contraste | 10% Destaque (CTA) |
| :--- | :--- | :--- | :--- |
| **Tech / Startup** | `#0B0B0C` (quase preto) | `#FFFFFF` (branco puro) | `#C6F432` (verde-limão) |
| **Elegante / Alta Conversão** | `#14213D` (azul-marinho) | `#F4EDE0` (creme) | Coral vibrante (CTA) |
| **Identidade Calma / Forte** | `#1F3D2B` (verde-floresta) | `#E8DCC4` (bege areia) | Roxo elétrico (CTA) |

Regra: a cor de **10%** é exclusiva para o CTA principal e estados ativos críticos — nunca espalhada em elementos decorativos.

---

## 4. Regras de Composição *Asset-First*

- Quando houver fotos reais, imagens de produto ou identidade visual fornecida, derive a paleta e a composição diretamente desses assets em vez de substituí-los por ícones genéricos.
- Alterne blocos de cor da marca com respiros brancos (ou superfícies neutras limpas) para ritmo visual.
- Use métricas reais em badges assimétricos (ex.: `+42%`, `-41%`) com `font-variant-numeric: tabular-nums`.
- Quando apropriado, prefira diagramas visuais com conectores SVG tracejados ou *hotspots* sobre o produto real em vez de listas estáticas de bullet points.
