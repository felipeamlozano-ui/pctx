/**
 * director-bridge.js — Lightweight postMessage bridge for pctx-desktop Director Mode.
 * Allows controlling scroll progress (0..1), pausing/resuming animations, and applying
 * live `studio.config.json` overrides inside the preview iframe.
 */
export function mountDirectorBridge(handlers = {}) {
  let paused = false;

  function onMessage(event) {
    const msg = event?.data;
    if (!msg || typeof msg !== "object" || msg.channel !== "pctx-studio-director") {
      return;
    }

    switch (msg.type) {
      case "set_scroll": {
        const p = Math.max(0, Math.min(1, Number(msg.progress) || 0));
        const max = Math.max(0, document.documentElement.scrollHeight - window.innerHeight);
        window.scrollTo({ top: p * max, behavior: "instant" });
        handlers.onScroll?.(p);
        break;
      }
      case "set_paused": {
        paused = Boolean(msg.paused);
        document.documentElement.dataset.studioPaused = paused ? "1" : "0";
        handlers.onPauseChange?.(paused);
        break;
      }
      case "apply_config": {
        if (msg.config && typeof msg.config === "object") {
          handlers.onConfig?.(msg.config);
        }
        break;
      }
      case "ping": {
        event.source?.postMessage(
          { channel: "pctx-studio-director", type: "pong", paused },
          event.origin || "*"
        );
        break;
      }
      default:
        break;
    }
  }

  window.addEventListener("message", onMessage);
  return {
    isPaused: () => paused,
    dispose: () => window.removeEventListener("message", onMessage),
  };
}
