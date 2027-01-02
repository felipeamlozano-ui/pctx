/**
 * LayeredStageRig — 4-layer editorial stage with zero overlap:
 * Layer 0: Atmospheric background + subtle film grain (configurable opacity)
 * Layer 1: Monumental display typography (14%-22% opacity) with counter-parallax
 * Layer 2: Alpha cutout subject + satellite layers across 3 depths
 * Layer 3: Safe-zone HUD anchored strictly to edges
 */
export function createLayeredStageRig(container, options = {}) {
  const cfg = {
    filmGrainOpacity: options.filmGrainOpacity ?? 0.03,
    protagonistMaxHeight: options.protagonistMaxHeight ?? "55vh",
    parallax: {
      bg: options.parallax?.bg ?? -0.18,
      midground: options.parallax?.midground ?? 0.08,
      foreground: options.parallax?.foreground ?? 0.18,
      hud: options.parallax?.hud ?? 0,
    },
    reducedMotion:
      options.reducedMotion ??
      (typeof window !== "undefined" &&
        window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches),
  };

  const layers = {
    bg: container.querySelector('[data-layer="bg"]'),
    type: container.querySelector('[data-layer="type"]'),
    mid: container.querySelector('[data-layer="mid"]'),
    fg: container.querySelector('[data-layer="fg"]'),
    hud: container.querySelector('[data-layer="hud"]'),
    grain: container.querySelector('[data-layer="grain"]'),
  };

  if (layers.grain) {
    layers.grain.style.opacity = String(Math.max(0, Math.min(0.15, cfg.filmGrainOpacity)));
    layers.grain.style.pointerEvents = "none";
  }

  // Above-the-fold rule (1280x720 & 1440x900): cap protagonist stage to 52vh-58vh
  // so cutout + depth typography + headline + primary CTA stay visible on frame 0.
  if (layers.mid && cfg.protagonistMaxHeight) {
    layers.mid.style.maxHeight = cfg.protagonistMaxHeight;
    layers.mid.querySelectorAll("img, picture, canvas").forEach((el) => {
      el.style.maxHeight = cfg.protagonistMaxHeight;
      el.style.width = "auto";
      el.style.objectFit = "contain";
    });
  }

  function applyProgress(rawProgress) {
    const p = Math.max(0, Math.min(1, Number(rawProgress) || 0));
    const offset = (p - 0.5) * 160;
    if (cfg.reducedMotion) {
      if (layers.type) layers.type.style.transform = "translate3d(0, 0, 0)";
      if (layers.mid) layers.mid.style.transform = "translate3d(0, 0, 0)";
      if (layers.fg) layers.fg.style.transform = "translate3d(0, 0, 0)";
      return;
    }
    if (layers.type) {
      layers.type.style.transform = `translate3d(0, ${(offset * cfg.parallax.bg).toFixed(2)}px, 0)`;
    }
    if (layers.mid) {
      layers.mid.style.transform = `translate3d(0, ${(offset * cfg.parallax.midground).toFixed(2)}px, 0)`;
    }
    if (layers.fg) {
      layers.fg.style.transform = `translate3d(0, ${(offset * cfg.parallax.foreground).toFixed(2)}px, 0)`;
    }
    if (layers.hud && cfg.parallax.hud !== 0) {
      layers.hud.style.transform = `translate3d(0, ${(offset * cfg.parallax.hud).toFixed(2)}px, 0)`;
    }
  }

  function updateConfig(next = {}) {
    if (typeof next.filmGrainOpacity === "number" && layers.grain) {
      cfg.filmGrainOpacity = Math.max(0, Math.min(0.15, next.filmGrainOpacity));
      layers.grain.style.opacity = String(cfg.filmGrainOpacity);
    }
    if (next.parallax) {
      cfg.parallax = { ...cfg.parallax, ...next.parallax };
    }
  }

  return { applyProgress, updateConfig, layers };
}
