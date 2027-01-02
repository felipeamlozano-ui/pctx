/**
 * DepthParallaxRig — Lightweight WebGL 2.5D depth-map parallax shader.
 * Consumes colorMap + depthMap produced by `pctx studio cutout` and `pctx studio depth`.
 * Enforces pixelRatio <= 2, IntersectionObserver RAF pausing, and 2D reduced-motion fallback.
 */
const VERT = `
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
  v_uv = a_pos * 0.5 + 0.5;
  v_uv.y = 1.0 - v_uv.y;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}`;

const FRAG = `
precision mediump float;
varying vec2 v_uv;
uniform sampler2D u_color;
uniform sampler2D u_depth;
uniform vec2 u_offset;
uniform float u_strength;
void main() {
  float d = texture2D(u_depth, v_uv).r;
  vec2 shifted = clamp(v_uv + u_offset * (d - 0.5) * u_strength, 0.0, 1.0);
  gl_FragColor = texture2D(u_color, shifted);
}`;

export function createDepthParallaxRig(canvas, { colorUrl, depthUrl, strength = 0.035 } = {}) {
  const reducedMotion =
    typeof window !== "undefined" &&
    window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;

  if (reducedMotion || !canvas) {
    return {
      fallback: true,
      setPointer() {},
      setScrollProgress() {},
      dispose() {},
    };
  }

  const gl = canvas.getContext("webgl2") || canvas.getContext("webgl");
  if (!gl) {
    return {
      fallback: true,
      setPointer() {},
      setScrollProgress() {},
      dispose() {},
    };
  }

  const compile = (type, src) => {
    const sh = gl.createShader(type);
    gl.shaderSource(sh, src);
    gl.compileShader(sh);
    return sh;
  };

  const prog = gl.createProgram();
  gl.attachShader(prog, compile(gl.VERTEX_SHADER, VERT));
  gl.attachShader(prog, compile(gl.FRAGMENT_SHADER, FRAG));
  gl.linkProgram(prog);
  gl.useProgram(prog);

  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const locPos = gl.getAttribLocation(prog, "a_pos");
  gl.enableVertexAttribArray(locPos);
  gl.vertexAttribPointer(locPos, 2, gl.FLOAT, false, 0, 0);

  const locOffset = gl.getUniformLocation(prog, "u_offset");
  const locStrength = gl.getUniformLocation(prog, "u_strength");
  const locColor = gl.getUniformLocation(prog, "u_color");
  const locDepth = gl.getUniformLocation(prog, "u_depth");
  gl.uniform1i(locColor, 0);
  gl.uniform1i(locDepth, 1);
  gl.uniform1f(locStrength, strength);

  const loadTex = (unit, url) =>
    new Promise((resolve) => {
      const tex = gl.createTexture();
      const img = new Image();
      img.crossOrigin = "anonymous";
      img.onload = () => {
        gl.activeTexture(gl.TEXTURE0 + unit);
        gl.bindTexture(gl.TEXTURE_2D, tex);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, img);
        resolve(tex);
      };
      img.onerror = () => resolve(null);
      img.src = url;
    });

  let active = true;
  let visible = true;
  let rafId = 0;
  let targetX = 0;
  let targetY = 0;
  let curX = 0;
  let curY = 0;

  function resize() {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const rect = canvas.getBoundingClientRect();
    canvas.width = Math.max(1, Math.round(rect.width * dpr));
    canvas.height = Math.max(1, Math.round(rect.height * dpr));
    gl.viewport(0, 0, canvas.width, canvas.height);
  }

  function tick() {
    if (!active || !visible) {
      rafId = 0;
      return;
    }
    curX += (targetX - curX) * 0.1;
    curY += (targetY - curY) * 0.1;
    gl.uniform2f(locOffset, curX, curY);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    rafId = requestAnimationFrame(tick);
  }

  const observer = new IntersectionObserver((entries) => {
    visible = entries.some((e) => e.isIntersecting);
    if (visible && active && !rafId) {
      rafId = requestAnimationFrame(tick);
    }
  });
  observer.observe(canvas);

  resize();
  window.addEventListener("resize", resize);
  Promise.all([loadTex(0, colorUrl), loadTex(1, depthUrl)]).then(() => {
    if (active && visible && !rafId) rafId = requestAnimationFrame(tick);
  });

  return {
    fallback: false,
    setPointer(nx, ny) {
      targetX = Math.max(-1, Math.min(1, nx));
      targetY = Math.max(-1, Math.min(1, ny));
    },
    setScrollProgress(p) {
      const clamped = Math.max(0, Math.min(1, p));
      targetY = (clamped - 0.5) * 1.2;
    },
    dispose() {
      active = false;
      if (rafId) cancelAnimationFrame(rafId);
      observer.disconnect();
      window.removeEventListener("resize", resize);
      gl.deleteProgram(prog);
      gl.deleteBuffer(buf);
    },
  };
}
