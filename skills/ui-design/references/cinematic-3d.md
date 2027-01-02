# Experiências Cinematográficas, Scrollytelling & 3D/WebGL (Camada 2 — `cinematic-3d`)

Carregue este módulo obrigatoriamente para projetos **Tier 2** (Editorial Scrollytelling), **Tier 3** (Cinematic 3D / Flagship) ou **Modo Híbrido** (Hero/Vitrine 3D + seções funcionais Tier 1).

---

## 1. Arquitetura de Palco em 4 Camadas (Profundidade Editorial / Flagship)

1. **Camada 0 — Atmosfera:** fundo reativo à paleta/capítulo atual + luz ambiente direcional ou shader/gradiente atmosférico sutil (nunca preto/branco chapado morto).
2. **Camada 1 — Tipografia Monumental:** display *edge-to-edge* (`clamp(4rem, 14vw, 16rem)`, `letter-spacing` apertado, ex. `-0.04em`) posicionada **atrás** do sujeito principal para gerar profundidade real.
3. **Camada 2 — Sujeito 3D / Parallax:** canvas `Three.js` com fundo transparente (`alpha: true`) ou recorte real em alta resolução flutuando **à frente** da tipografia, acompanhado de elementos satélites (peças, partículas, anéis de energia, ingredientes) em velocidades distintas de parallax.
4. **Camada 3 — HUD Flutuante:** micro-rótulos técnicos, métricas vivas, pílulas e CTA principal em vidro sutil (`backdrop-filter`) sem bloquear o protagonista.

---

## 2. Stack Cinematográfica Padrão

- **Scroll com inércia física:** `Lenis` sincronizado ao `requestAnimationFrame` / ticker do GSAP (evite scroll seco padrão em Tier 2/3):
  ```js
  const lenis = new Lenis({ duration: 1.15, smoothWheel: true });
  lenis.on('scroll', ScrollTrigger.update);
  gsap.ticker.add((time) => lenis.raf(time * 1000));
  gsap.ticker.lagSmoothing(0);
  ```
- **Coreografia de cena:** `GSAP` + `ScrollTrigger` (`pin: true`, `scrub: 1`) acoplando o progresso do scroll (`0 → 1`) diretamente à câmera 3D, rotação do objeto, vista explodida (*exploded view*), revelação por `clip-path` e transição de iluminação entre capítulos.
- **Motor 3D:**
  - Sites estáticos sem build: `Three.js` via ES Modules / CDN (`esm.sh` ou `unpkg`) com `<script type="importmap">`:
    ```html
    <script type="importmap">
    {
      "imports": {
        "three": "https://unpkg.com/three@0.170.0/build/three.module.js",
        "three/addons/": "https://unpkg.com/three@0.170.0/examples/jsm/"
      }
    }
    </script>
    ```
  - Projetos React / Next.js: `@react-three/fiber` + `@react-three/drei`.

---

## 3. Iluminação & Materiais PBR de Estúdio (Proibido "3D de 2005")

- **Tone mapping e espaço de cor:**
  - `renderer.toneMapping = THREE.ACESFilmicToneMapping;`
  - `renderer.toneMappingExposure = 1.05;` (ajustar entre `0.9` e `1.2`)
  - `renderer.outputColorSpace = THREE.SRGBColorSpace;`
- **Ambiente refletivo procedural:** usar `PMREMGenerator` + `RoomEnvironment` (de `three/addons/environments/RoomEnvironment.js`) ou HDRI leve para reflexos metálicos realistas.
- **Iluminação de estúdio em 3 pontos:**
  - *Key Light* direcional principal (ex. quente ou neutra) definindo volume.
  - *Rim Light* na cor de destaque da marca para recortar a silhueta contra a atmosfera escura.
  - *Fill Light* suave para evitar sombras totalmente esmagadas.
  - **Proibido** depender apenas de `AmbientLight` chapada ou usar `MeshBasicMaterial` em superfícies principais.
- **Materiais PBR:** usar `MeshPhysicalMaterial` / `MeshStandardMaterial` com variação intencional de:
  - `metalness` (alumínio escovado, chassi anodizado, parafusos)
  - `roughness` (fosco vs. acetinado vs. vidro)
  - `clearcoat` / `clearcoatRoughness` (vidro frontal, verniz automotivo, painéis)
  - `emissive` / `emissiveIntensity` sutis para telas, LEDs de status e fluxos de energia.

---

## 4. Hierarquia de Ativos (Regra Anti-SVG Primitivo)

1. **Prioridade 1 — Assets reais do usuário:** modelos `.glb` / `.gltf`, fotos recortadas PNG/WebP em alta resolução ou vídeos curtos em loop.
2. **Prioridade 2 — Modelo 3D procedural de alta qualidade em Three.js:** quando não houver assets externos, construir o produto combinando:
   - Geometrias chanfradas (`RoundedBoxGeometry` de `three/addons/geometries/RoundedBoxGeometry.js`, `ExtrudeGeometry`, `CylinderGeometry`, `TorusGeometry`).
   - Detalhes de engenharia: aletas/dissipadores de calor, molduras chanfradas, conectores, vidros translúcidos, parafusos e LEDs.
   - Telas/displays vivos com **`CanvasTexture`** dinâmica atualizada em tempo real.
   - Partículas/feixes de energia 3D (pontos ou tubos `CatmullRomCurve3` com material emissivo).
   - **Vista explodida (*exploded view*) guiada por scroll** para hardware/produtos técnicos: separar chassi frontal, núcleo eletrônico/inversor, dissipadores, módulos de bateria e placa traseira ao longo do eixo Z/Y, com anotações/hotspots HTML sincronizados.
3. **Proibido:** caixas, retângulos ou ícones SVG 2D desenhados à mão fingindo ser produto físico ou hardware.

---

## 5. Guardrails de Performance, Responsividade & Fallback

- **Pixel ratio & qualidade:**
  - `renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));`
  - `new THREE.WebGLRenderer({ canvas, alpha: true, antialias: true, powerPreference: 'high-performance' });`
- **Ciclo de vida & economia de GPU:**
  - Usar `IntersectionObserver` para **pausar o loop `requestAnimationFrame`** quando o canvas 3D estiver fora da viewport.
  - Fazer `dispose()` em geometrias, materiais, texturas e `renderer` ao desmontar/trocar de cena.
- **Responsividade mobile (`<= 768px`):**
  - Adaptar `camera.fov` e `camera.position.z` (afastar a câmera no aspecto retrato para nunca cortar o produto nas bordas em `360px`).
  - Reduzir densidade de partículas e segmentos desnecessários para manter fluidez.
- **Fallback obrigatório (WebGL & `prefers-reduced-motion`):**
  - Envolver a criação do `WebGLRenderer` em `try/catch` e ouvir `webglcontextlost`; se falhar, exibir um fallback visual limpo de alto contraste (card técnico/imagem estilizada) sem quebrar o layout nem gerar erros de console.
  - Quando `@media (prefers-reduced-motion: reduce)` estiver ativo: desativar *scrub* pesado, `Lenis` e rotação contínua, apresentando a cena em ângulo hero estático limpo.

---

## 6. Armadilhas Reais de Composição (Evitar em Produção)

1. **Zona segura entre copy/HUD e sujeito 3D:** nunca sobrepor headline ou parágrafo sobre a tela/rosto do hardware. No desktop, desloque o grupo 3D ou reserve uma coluna limpa para a tipografia (ou aplique `backdrop-filter`/gradiente sutil de proteção); no mobile (`<= 768px`), **empilhe palco 3D acima e copy/CTAs abaixo** (`flex-direction: column`).
2. **Hotspots sem colisão na vista explodida:** filtre hotspots por capítulo ativo e distribua seus pontos de ancoragem em **offsets verticais (`Y`) e laterais (`X`) distintos** para que dois rótulos projetados nunca se sobreponham no mesmo eixo `Z`.
3. **Contraste de silhueta em hardware escuro:** ao renderizar módulos preto/carvão sobre atmosfera escura, garanta *Rim Light* lateral/superior suficiente + *Fill Light* direcional e variação clara de `metalness`/`roughness` entre borda chanfrada e tampa frontal para que o equipamento não suma no fundo.
4. **Alvos táteis mobile em pílulas/abas:** em `<= 768px`, mantenha `min-height: 48px` em botões, CTAs e abas de capítulo/telemetria (evitar `44px` em botões de texto).
