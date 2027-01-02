/**
 * SceneTransitionRig — Sequential chapter transitions (zero overlapping crossfades),
 * clip-path wipes, and mathematically hardened `safeCountUp()`.
 */
export function clamp01(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return 0;
  return Math.min(1, Math.max(0, n));
}

/**
 * Hardened count-up animation:
 * - Initializes startTime INSIDE the first rAF callback (prevents negative elapsed bugs)
 * - Strictly clamps progress to [0, 1] before easing
 * - Writes exact formatted `target` value on completion
 */
export function safeCountUp(el, target, options = {}) {
  if (!el) return;
  const duration = Math.max(16, Number(options.duration) || 900);
  const decimals = Number.isInteger(options.decimals) ? options.decimals : 0;
  const prefix = options.prefix || "";
  const suffix = options.suffix || "";
  const format = (v) =>
    `${prefix}${v.toLocaleString("pt-BR", {
      minimumFractionDigits: decimals,
      maximumFractionDigits: decimals,
    })}${suffix}`;

  const reduced =
    typeof window !== "undefined" &&
    window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;
  if (reduced) {
    el.textContent = format(target);
    return;
  }

  let startTime = null;
  function step(now) {
    if (startTime === null) startTime = now;
    const t = clamp01((now - startTime) / duration);
    const eased = 1 - Math.pow(1 - t, 3);
    const current = Math.max(0, Math.min(target, target * eased));
    el.textContent = t >= 1 ? format(target) : format(current);
    if (t < 1) {
      requestAnimationFrame(step);
    }
  }
  requestAnimationFrame(step);
}

/**
 * Sequential chapter controller: Chapter N finishes exiting (opacity 0)
 * BEFORE Chapter N+1 begins entering (opacity 0 -> 1).
 */
export function applySequentialChapters(chapters, rawProgress) {
  const p = clamp01(rawProgress);
  const count = chapters.length;
  if (count === 0) return;

  const span = 1 / count;
  chapters.forEach((el, idx) => {
    const start = idx * span;
    const end = (idx + 1) * span;
    const local = (p - start) / span;

    // Exit window: last 18% of chapter; Enter window: first 18% of chapter.
    let opacity = 0;
    let y = 24;
    if (local >= 0 && local <= 1) {
      if (local < 0.18 && idx > 0) {
        const t = clamp01(local / 0.18);
        opacity = t;
        y = (1 - t) * 20;
      } else if (local > 0.82 && idx < count - 1) {
        const t = clamp01((1 - local) / 0.18);
        opacity = t;
        y = -(1 - t) * 20;
      } else {
        opacity = 1;
        y = 0;
      }
    }
    el.style.opacity = opacity.toFixed(3);
    el.style.transform = `translate3d(0, ${y.toFixed(1)}px, 0)`;
    el.style.pointerEvents = opacity > 0.5 ? "auto" : "none";
    el.setAttribute("aria-hidden", opacity > 0.05 ? "false" : "true");
  });
}
