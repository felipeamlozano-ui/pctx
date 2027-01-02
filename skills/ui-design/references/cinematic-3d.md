# Experiências Cinematográficas, Scrollytelling & Direção de Arte Flagship (Camada 2 — `cinematic-3d`)

Carregue este módulo obrigatoriamente para projetos **Tier 2** (Editorial Scrollytelling), **Tier 3** (Cinematic / Flagship) ou **Modo Híbrido** (Hero/Vitrine cinematográfica + seções funcionais Tier 1).

---

## A. Studio Asset Pipeline (Hierarquia Obrigatória de Ativos)

**Proibido Fake-3D Procedural de Produto:** nunca modele produtos físicos, hardware, embalagens, alimentos ou dispositivos usando primitivas geométricas Three.js (`BoxGeometry`, `CylinderGeometry`, `SphereGeometry`) nem retângulos SVG desenhados à mão.

1. **Prioridade 1 — Assets reais do usuário:** modelos `.glb` / `.gltf` reais, fotos recortadas (PNG/WebP), renders de estúdio ou vídeos curtos fornecidos no projeto.
2. **Prioridade 2 — Geração de Imagens Fotorrealistas via Nano Banana 3 (Asset-First Gerado por IA):**
   - Quando o usuário não fornecer assets e o ambiente do agente dispuser de ferramenta de geração de imagens (ex.: `generate_image`), **use preferencialmente o modelo Nano Banana 3** (ou o gerador de alta fidelidade disponível) na Fase 1 / início da Fase 2 para produzir assets reais de estúdio **antes** de montar o layout.
   - **Pacote mínimo de assets gerados para sites flagship:**
     - **Hero Shot do Produto:** render fotorrealista de estúdio (iluminação em 3 pontos, lente 85mm/macro, reflexos PBR naturais, zero texto aleatório/deformado) com fundo limpo/sólido pronto para recorte ou composição transparente (`mix-blend-mode` / remoção de fundo para PNG/WebP com alpha real). Quando um render de fundo escuro for composto sobre canvas escuro, aplicar máscara radial suave (`mask-image: radial-gradient(ellipse 74% 74% at 50% 50%, #000 55%, transparent 100%)`) para eliminar qualquer emenda retangular visível nas bordas.
     - **Vista Interna / Explodida ou Ângulos Secundários:** 1–2 variações mantendo rigorosamente a mesma identidade industrial, cores e proporções do Hero Shot para transições de capítulo no scroll.
     - **Elementos Satélites Recortados (opcional por domínio):** peças flutuantes, módulos, ingredientes ou detalhes macro em fundo isolado para parallax em múltiplas velocidades (estilo Oakberry).
     - **Fotografia Editorial / Texturas Atmosféricas:** fotos de ambiente real ou macro de materiais para seções de quebra de ritmo.
   - **Regras de Direção de Arte nos Prompts do Nano Banana 3:**
     - Especificar enquadramento exato: centralizado com **margem de respiro de 20%** nas bordas para nunca cortar no recorte ou no parallax.
     - Especificar ângulo de câmera, tipo de iluminação (*softbox key light + subtle colored rim light* alinhada à cor de destaque `10%`), acabamento de material (*anodized matte aluminum, brushed titanium, frosted glass*) e fundo uniforme de alto contraste para extração limpa de alpha.
     - Proibir colagens genéricas, fundos poluídos ou texto escrito pela IA sobre o produto.
3. **Prioridade 3 — Sequência de Frames / Vídeo Controlado por Scroll (`<canvas>` Scrub):**
   - Para transições cinematográficas contínuas (estilo Apple/POAI), sincronizar uma sequência de frames ou vídeo curto ao progresso do scroll via GSAP `ScrollTrigger`.
4. **Prioridade 4 — Fallback de Código Puro (quando NÃO houver assets reais NEM ferramenta de geração de imagem no ambiente):**
   - **Proibido** tentar esculpir o produto em primitivas 3D.
   - Usar **WebGL/GLSL abstrato de alta qualidade** (campos volumétricos de energia, ondas de partículas, shaders fluidos com iluminação atmosférica, distorção óptica) combinado com **tipografia editorial monumental e interfaces reais de alta fidelidade** — jamais blocos pretos fingindo ser hardware.

---

## B. Zonas Seguras & Composição Sem Colisão (Zero Overlap)

Apenas **2 geometrias de palco válidas** em Heroes e capítulos pinados:

1. **Palco Central (estilo Oakberry / Apple):** protagonista centralizado na viewport + tipografia monumental **atrás** dele (`z-index` inferior) + HUD/métricas/CTA ancorados estritamente nas bordas (topo, rodapé ou cantos com margem segura). **Proibido** passar títulos, parágrafos ou botões por cima do corpo do produto.
   - **Primeira Dobra Inteira (`1280×720` e `1440×900`):** limitar o palco visual do protagonista a **`max-height: 52vh–58vh`** (o `LayeredStageRig.js` já aplica `55vh` por padrão) para que **protagonista recortado + tipografia de profundidade + headline + CTA principal** apareçam juntos já no frame `0`, sem empurrar título nem CTA para fora da tela em laptops `720p`.
2. **Palco Split 50/50:** bloco editorial travado em `max-width: 44%` de um lado e protagonista deslocado fisicamente para o lado oposto (no CSS ou no espaço de câmera), mantendo corredor de respiro livre entre eles. No mobile (`<= 768px`), **empilhar verticalmente** (visual no topo, copy abaixo) sem sobreposição.

- **Transições Sequenciais de Capítulo (Proibido Encavalamento):** em seções pinadas com múltiplos capítulos, o capítulo `N` deve concluir **totalmente** sua saída (`opacity: 0` + deslocamento fora da zona) **antes** do capítulo `N+1` começar a entrar (`opacity: 0 → 1`). Nunca fazer crossfade sobreposto no mesmo espaço de texto.
- **Hotspots & Anotações:** ancorar cada callout fora da caixa delimitadora de títulos, parágrafos e CTAs, usando linhas conectoras limpas apontando para o ponto exato do produto, com offsets verticais (`Y`) e laterais (`X`) distintos para zero colisão.

---

## C. Direção de Arte Cinematográfica Real (Quebra de Monotonia)

- **Alternância de Atmosfera entre Capítulos:** **proibido** fazer o site inteiro numa única coluna preta contínua. Estruture ritmo visual entre blocos contrastantes — ex.: Hero escuro atmosférico → capítulo editorial claro/off-white (`#F4F3EE`) ou de cor forte da marca revelando engenharia/história → vitrine interativa → seção funcional escura de precisão — conectados por transições de `clip-path`, mudança suave de `background-color` no scroll ou seções em camadas.
- **Tipografia Monumental Visível em Profundidade:** texto display atrás do protagonista deve ter contraste real e legível (**`12%–22%` de opacidade** em fundos escuros ou cor tonal forte em fundos coloridos — nunca `3%` invisível), reagindo em parallax inverso ao scroll.
- **Tipografia Cinética & Textura de Cinema:** revelar headlines linha por linha dentro de máscaras (`overflow: hidden`, `translateY(110%) → 0%`), adicionar *film grain* sutil (`2%–4%` de opacidade) sobre fundos atmosféricos e aplicar mudanças reais de escala/ângulo/asset entre capítulos (nunca deixar o objeto estático na mesma pose o site inteiro).

---

## D. Stack & Guardrails Técnicos

- **Scroll com inércia física:** `Lenis` sincronizado ao ticker do `GSAP` + `ScrollTrigger` (`scrub: 1`). Desativar *scrub* pesado e `Lenis` quando `@media (prefers-reduced-motion: reduce)` estiver ativo.
- **Se WebGL abstrato (Prioridade 4) ou `.glb` real (Prioridade 1):**
  - `renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2))`, `ACESFilmicToneMapping`, `SRGBColorSpace`.
  - Pausar `requestAnimationFrame` via `IntersectionObserver` fora da viewport e chamar `dispose()` ao desmontar.
  - Fallback limpo via `try/catch` + `webglcontextlost`.
- **Responsividade mobile (`<= 768px`):**
  - Empilhar visual acima da copy, sem cortar o produto e com **`min-height: 48px`** em botões, CTAs e abas segmentadas.
- **Imagens geradas/reais:** usar `loading="eager"` apenas no Hero shot e `loading="lazy"` + `decoding="async"` nas seções seguintes; definir `width`/`height` ou `aspect-ratio` para zero layout shift (CLS).

---

## E. Fluxo Oficial com `pctx Studio` (Asset Lab & Rigs Pré-Calibrados)

Em projetos **Tier 2**, **Tier 3** ou **Modo Híbrido**, opere o pipeline local do `pctx Studio` em vez de reescrever motores visuais do zero:

1. **Fase 1 — Diagnóstico e Scaffolding:**
   - Execute `pctx studio doctor` (confere GPU/VRAM, Python venv, FFmpeg, Blender e ComfyUI local).
   - Execute `pctx studio init <dir> [--preset flagship|product-3d|editorial]` para gerar `shotlist.json`, `studio.config.json` e copiar os rigs oficiais em `<dir>/studio/rigs/`.
   - Preencha `shotlist.json` e `studio.config.json` antes de implementar as telas.
2. **Processamento Local de Keyframes & Vídeo:**
   - Gere keyframes em estúdio com **Nano Banana 3** (fundo uniforme de alto contraste e **20% de margem** nas bordas).
   - Passe obrigatoriamente por `pctx studio cutout <in> --out <out>` + `pctx studio depth <in> --out <out>` (para alimentar `LayeredStageRig` e `DepthParallaxRig`) ou `pctx studio slice-video <video.mp4> --out-dir <dir>` (para `ScrollSequenceRig`).
   - Gere variantes responsivas com `pctx studio optimize <in> --out-dir <dir>`.
3. **Reúso Obrigatório dos Rigs Oficiais (`studio/rigs/`):**
   - **Nunca** reescreva do zero o parallax 2.5D, o player de sequência em `<canvas>`, a transição sequencial de capítulos ou o `count-up`. Importe e configure `LayeredStageRig.js`, `DepthParallaxRig.js`, `ScrollSequenceRig.js`, `SceneTransitionRig.js` (`safeCountUp`), `Studio3DRig.js` (exclusivamente para `.glb`/`.gltf` reais) e `director-bridge.js`.

