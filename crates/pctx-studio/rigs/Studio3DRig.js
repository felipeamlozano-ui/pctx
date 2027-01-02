/**
 * Studio3DRig — Pre-calibrated Three.js preset EXCLUSIVELY for real `.glb`/`.gltf` assets.
 * Never build fake-3D product hardware from BoxGeometry/CylinderGeometry primitives.
 */
export function createStudio3DRig(container, { THREE, GLTFLoader, RoomEnvironment, glbUrl } = {}) {
  if (!container || !THREE || !glbUrl) {
    return {
      fallback: true,
      setScrollProgress() {},
      dispose() {},
    };
  }

  const reducedMotion =
    typeof window !== "undefined" &&
    window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;

  let renderer;
  try {
    renderer = new THREE.WebGLRenderer({
      antialias: true,
      alpha: true,
      powerPreference: "high-performance",
    });
  } catch {
    return {
      fallback: true,
      setScrollProgress() {},
      dispose() {},
    };
  }

  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.08;
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  container.appendChild(renderer.domElement);

  const scene = new THREE.Scene();
  if (RoomEnvironment && THREE.PMREMGenerator) {
    const pmrem = new THREE.PMREMGenerator(renderer);
    scene.environment = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
  }

  const camera = new THREE.PerspectiveCamera(34, 16 / 9, 0.1, 100);
  camera.position.set(0, 0.8, 4.2);

  // Studio 3-point lighting.
  const key = new THREE.DirectionalLight(0xffffff, 2.4);
  key.position.set(4, 5, 4);
  const fill = new THREE.DirectionalLight(0xdce6f5, 0.8);
  fill.position.set(-4, 2, 2);
  const rim = new THREE.DirectionalLight(0xc8f135, 1.3);
  rim.position.set(0, 3, -4);
  scene.add(key, fill, rim);

  let model = null;
  let visible = true;
  let active = true;
  let rafId = 0;
  let targetProgress = 0;

  if (GLTFLoader) {
    const loader = new GLTFLoader();
    loader.load(glbUrl, (gltf) => {
      model = gltf.scene;
      scene.add(model);
      renderer.render(scene, camera);
    });
  }

  function resize() {
    const w = Math.max(1, container.clientWidth);
    const h = Math.max(1, container.clientHeight);
    camera.aspect = w / h;
    camera.fov = w <= 768 ? 44 : 34;
    camera.updateProjectionMatrix();
    renderer.setSize(w, h);
  }

  function render() {
    if (!active || !visible) {
      rafId = 0;
      return;
    }
    if (model && !reducedMotion) {
      model.rotation.y = targetProgress * Math.PI * 1.25;
      camera.position.y = 0.8 + Math.sin(targetProgress * Math.PI) * 0.45;
      camera.lookAt(0, 0.15, 0);
    }
    renderer.render(scene, camera);
    rafId = requestAnimationFrame(render);
  }

  const observer = new IntersectionObserver((entries) => {
    visible = entries.some((e) => e.isIntersecting);
    if (visible && active && !rafId) rafId = requestAnimationFrame(render);
  });
  observer.observe(container);

  resize();
  window.addEventListener("resize", resize);
  rafId = requestAnimationFrame(render);

  return {
    fallback: false,
    setScrollProgress(p) {
      targetProgress = Math.max(0, Math.min(1, Number(p) || 0));
    },
    dispose() {
      active = false;
      if (rafId) cancelAnimationFrame(rafId);
      observer.disconnect();
      window.removeEventListener("resize", resize);
      renderer.dispose();
      renderer.domElement.remove();
    },
  };
}
