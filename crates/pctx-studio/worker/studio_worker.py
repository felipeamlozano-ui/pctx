#!/usr/bin/env python3
"""
pctx Studio local Python worker.

Protocol:
- Reads a single JSON command line from stdin.
- Writes ONLY JSONL events to stdout (zero stray prints):
    {"event": "progress", "pct": 45, "stage": "infer_birefnet"}
    {"event": "done", "outputs": [...], "data": {...}}
    {"event": "error", "message": "..."}
"""
from __future__ import annotations

import json
import os
import sys
from pathlib import Path


def emit(event: str, **kwargs) -> None:
    payload = {"event": event, **kwargs}
    sys.stdout.write(json.dumps(payload) + "\n")
    sys.stdout.flush()


def progress(pct: int, stage: str) -> None:
    emit("progress", pct=max(0, min(100, int(pct))), stage=stage)


def probe_hardware(models_dir: str) -> dict:
    gpu_backend = None
    gpu_name = None
    vram_total_mb = None
    vram_free_mb = None
    onnx_providers: list[str] = []

    try:
        import onnxruntime as ort  # type: ignore

        onnx_providers = list(ort.get_available_providers())
    except Exception:
        pass

    try:
        import torch  # type: ignore

        if torch.cuda.is_available():
            gpu_backend = "cuda"
            gpu_name = torch.cuda.get_device_name(0)
            free_b, total_b = torch.cuda.mem_get_info(0)
            vram_free_mb = int(free_b // (1024 * 1024))
            vram_total_mb = int(total_b // (1024 * 1024))
        elif hasattr(torch.backends, "mps") and torch.backends.mps.is_available():
            gpu_backend = "mps"
            gpu_name = "Apple Silicon MPS"
    except Exception:
        pass

    cached: list[str] = []
    mdir = Path(models_dir)
    if mdir.is_dir():
        cached = sorted(p.name for p in mdir.iterdir())

    return {
        "gpu_backend": gpu_backend,
        "gpu_name": gpu_name,
        "vram_total_mb": vram_total_mb,
        "vram_free_mb": vram_free_mb,
        "onnx_providers": onnx_providers,
        "cached_models": cached,
    }


def autocrop_rgba(img, padding_pct: float = 10.0):
    bbox = img.getbbox()
    if not bbox:
        return img
    x0, y0, x1, y1 = bbox
    w, h = img.size
    pad = int(round(max(x1 - x0, y1 - y0) * max(0.0, min(45.0, padding_pct)) / 100.0))
    return img.crop((max(0, x0 - pad), max(0, y0 - pad), min(w, x1 + pad), min(h, y1 + pad)))


def op_cutout(cmd: dict) -> list[str]:
    from PIL import Image
    import numpy as np

    inp = Path(cmd["input"])
    out = Path(cmd["output"])
    padding_pct = float(cmd.get("padding_pct", 10.0))
    models_dir = cmd.get("models_dir", str(Path.home() / ".pctx" / "studio" / "models"))
    os.environ.setdefault("HF_HOME", models_dir)

    progress(15, "load_image")
    img = Image.open(inp).convert("RGB")

    # Prefer BiRefNet when transformers + torch are available; fallback to corner-distance matte.
    try:
        import torch  # type: ignore
        from transformers import AutoModelForImageSegmentation  # type: ignore
        from torchvision import transforms  # type: ignore

        progress(30, "load_birefnet")
        device = "cuda" if torch.cuda.is_available() else "cpu"
        model_id = "ZhengPeng7/BiRefNet_lite" if device == "cpu" else "ZhengPeng7/BiRefNet"
        model = AutoModelForImageSegmentation.from_pretrained(model_id, trust_remote_code=True)
        model.to(device).eval()

        progress(55, "infer_birefnet")
        tf = transforms.Compose([
            transforms.Resize((1024, 1024)),
            transforms.ToTensor(),
            transforms.Normalize([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]),
        ])
        tensor = tf(img).unsqueeze(0).to(device)
        with torch.no_grad():
            pred = model(tensor)[-1].sigmoid().cpu()[0].squeeze().numpy()
        mask = Image.fromarray((pred * 255).clip(0, 255).astype(np.uint8)).resize(img.size)
        rgba = img.convert("RGBA")
        rgba.putalpha(mask)
    except Exception:
        progress(50, "fallback_studio_matte")
        arr = np.asarray(img, dtype=np.float32)
        corners = np.array([arr[0, 0], arr[0, -1], arr[-1, 0], arr[-1, -1]], dtype=np.float32)
        bg = corners.mean(axis=0)
        dist = np.linalg.norm(arr - bg, axis=2)
        tol = 26.0
        feather = 18.0
        alpha = np.clip((dist - tol) / feather, 0.0, 1.0) * 255.0
        rgba_arr = np.dstack([arr, alpha]).astype(np.uint8)
        rgba = Image.fromarray(rgba_arr, mode="RGBA")

    progress(85, "autocrop_and_save")
    rgba = autocrop_rgba(rgba, padding_pct)
    out.parent.mkdir(parents=True, exist_ok=True)
    rgba.save(out)
    return [str(out)]


def op_depth(cmd: dict) -> list[str]:
    from PIL import Image
    import numpy as np

    inp = Path(cmd["input"])
    out = Path(cmd["output"])
    models_dir = cmd.get("models_dir", str(Path.home() / ".pctx" / "studio" / "models"))
    os.environ.setdefault("HF_HOME", models_dir)

    progress(15, "load_image")
    img = Image.open(inp).convert("RGB")

    try:
        from transformers import pipeline as hf_pipeline  # type: ignore

        progress(35, "load_depth_anything_v2")
        pipe = hf_pipeline(
            task="depth-estimation",
            model="depth-anything/Depth-Anything-V2-Small-hf",
        )
        progress(65, "infer_depth")
        result = pipe(img)
        depth_img = result["depth"].resize(img.size)
    except Exception as exc:
        raise RuntimeError(f"Depth Anything V2 unavailable: {exc}") from exc

    progress(90, "normalize_and_save")
    arr = np.asarray(depth_img, dtype=np.float32)
    mn, mx = float(arr.min()), float(arr.max())
    if mx > mn:
        arr = (arr - mn) / (mx - mn)
    depth_png = Image.fromarray((arr * 255.0).clip(0, 255).astype(np.uint8), mode="L")
    out.parent.mkdir(parents=True, exist_ok=True)
    depth_png.save(out)
    return [str(out)]


def op_upscale(cmd: dict) -> list[str]:
    from PIL import Image

    inp = Path(cmd["input"])
    out = Path(cmd["output"])
    scale = max(2, min(4, int(cmd.get("scale", 2))))

    progress(20, "load_image")
    img = Image.open(inp)
    progress(60, f"lanczos_upscale_{scale}x")
    up = img.resize((img.width * scale, img.height * scale), Image.Resampling.LANCZOS)
    out.parent.mkdir(parents=True, exist_ok=True)
    up.save(out)
    return [str(out)]


def main() -> int:
    raw = sys.stdin.readline()
    if not raw.strip():
        emit("error", message="empty command on stdin")
        return 1

    try:
        cmd = json.loads(raw)
        op = cmd.get("op", "")
        if op == "probe":
            info = probe_hardware(cmd.get("models_dir", str(Path.home() / ".pctx" / "studio" / "models")))
            emit("done", outputs=[], data=info)
        elif op == "cutout":
            outputs = op_cutout(cmd)
            emit("done", outputs=outputs, data={})
        elif op == "depth":
            outputs = op_depth(cmd)
            emit("done", outputs=outputs, data={})
        elif op == "upscale":
            outputs = op_upscale(cmd)
            emit("done", outputs=outputs, data={})
        else:
            emit("error", message=f"unknown op: {op}")
            return 1
        return 0
    except Exception as exc:
        emit("error", message=str(exc))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
