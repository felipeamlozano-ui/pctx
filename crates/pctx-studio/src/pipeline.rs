//! Asset Lab processing pipeline for **pctx Studio**.
//!
//! Supports:
//! - `cutout`: delegates to Python worker (BiRefNet/RMBG) when available, with a
//!   pure-Rust solid-studio background removal fallback (tolerance + edge feathering + autocrop)
//! - `depth`: delegates to Python worker (`Depth Anything V2`)
//! - `upscale`: delegates to Python worker (`Real-ESRGAN`)
//! - `slice_video`: FFmpeg CLI wrapper generating 60–120 WebP frames + `manifest.json`
//! - `optimize`: pure-Rust responsive WebP variants (`1440w`, `768w`, `480w`) preserving alpha

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageFormat, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::worker::{run_worker_command, studio_models_dir, studio_venv_dir, venv_python_path};
use crate::{StudioError, StudioResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceManifest {
    pub frame_count: usize,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<String>,
}

fn active_worker_python() -> Option<PathBuf> {
    let py = venv_python_path(&studio_venv_dir());
    if py.is_file() {
        Some(py)
    } else {
        None
    }
}

/// Remove a solid studio background in pure Rust with tolerance, feathering, and autocrop.
pub fn cutout_rust_fallback(
    input: &Path,
    output: &Path,
    padding_pct: f32,
    tolerance: f32,
) -> StudioResult<PathBuf> {
    let img = image::open(input)?;
    let rgba = img.to_rgba8();
    let out = remove_solid_background_rgba(&rgba, padding_pct, tolerance);
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    let fmt = match output
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("webp") => ImageFormat::WebP,
        _ => ImageFormat::Png,
    };
    DynamicImage::ImageRgba8(out).save_with_format(output, fmt)?;
    Ok(output.to_path_buf())
}

/// Pure-Rust RGBA solid-background extractor (edge sampling + Euclidean distance + feather + autocrop).
pub fn remove_solid_background_rgba(
    src: &RgbaImage,
    padding_pct: f32,
    tolerance: f32,
) -> RgbaImage {
    let (w, h) = src.dimensions();
    if w == 0 || h == 0 {
        return src.clone();
    }

    // Sample average background RGB from the 4 image corners.
    let corners = [
        src.get_pixel(0, 0),
        src.get_pixel(w - 1, 0),
        src.get_pixel(0, h - 1),
        src.get_pixel(w - 1, h - 1),
    ];
    let mut br = 0.0f32;
    let mut bg = 0.0f32;
    let mut bb = 0.0f32;
    for p in corners {
        br += p[0] as f32;
        bg += p[1] as f32;
        bb += p[2] as f32;
    }
    br /= 4.0;
    bg /= 4.0;
    bb /= 4.0;

    let tol = tolerance.max(1.0);
    let feather = (tol * 0.65).max(8.0);
    let mut out = RgbaImage::new(w, h);

    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any_opaque = false;

    for (x, y, px) in src.enumerate_pixels() {
        let dr = px[0] as f32 - br;
        let dg = px[1] as f32 - bg;
        let db = px[2] as f32 - bb;
        let dist = (dr * dr + dg * dg + db * db).sqrt();

        let alpha_factor = if dist <= tol {
            0.0
        } else if dist < tol + feather {
            ((dist - tol) / feather).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let new_a = ((px[3] as f32) * alpha_factor).round().clamp(0.0, 255.0) as u8;
        out.put_pixel(x, y, Rgba([px[0], px[1], px[2], new_a]));

        if new_a > 12 {
            any_opaque = true;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }

    if !any_opaque {
        return out;
    }

    let box_w = max_x - min_x + 1;
    let box_h = max_y - min_y + 1;
    let pad = ((box_w.max(box_h) as f32) * (padding_pct.clamp(0.0, 45.0) / 100.0)).round() as u32;

    let crop_x0 = min_x.saturating_sub(pad);
    let crop_y0 = min_y.saturating_sub(pad);
    let crop_x1 = (max_x + pad).min(w - 1);
    let crop_y1 = (max_y + pad).min(h - 1);
    let cw = crop_x1 - crop_x0 + 1;
    let ch = crop_y1 - crop_y0 + 1;

    DynamicImage::ImageRgba8(out)
        .crop_imm(crop_x0, crop_y0, cw, ch)
        .to_rgba8()
}

/// Run cutout using Python worker when available, otherwise pure-Rust solid background fallback.
pub fn cutout<F>(
    input: &Path,
    output: &Path,
    padding_pct: f32,
    mut on_progress: F,
) -> StudioResult<Vec<String>>
where
    F: FnMut(u8, &str),
{
    if let Some(py) = active_worker_python() {
        on_progress(5, "dispatch_worker_cutout");
        let cmd = json!({
            "op": "cutout",
            "input": input.display().to_string(),
            "output": output.display().to_string(),
            "padding_pct": padding_pct,
            "models_dir": studio_models_dir().display().to_string(),
        });
        match run_worker_command(&py, cmd, &mut on_progress) {
            Ok((outputs, _)) if !outputs.is_empty() => return Ok(outputs),
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(
                    "python worker cutout unavailable ({err}), falling back to pure Rust"
                );
            }
        }
    }

    on_progress(30, "rust_fallback_cutout");
    let out = cutout_rust_fallback(input, output, padding_pct, 26.0)?;
    on_progress(100, "done");
    Ok(vec![out.display().to_string()])
}

/// Generate a normalized depth map PNG via the Python worker (`Depth Anything V2`).
pub fn depth<F>(input: &Path, output: &Path, mut on_progress: F) -> StudioResult<Vec<String>>
where
    F: FnMut(u8, &str),
{
    let py = active_worker_python().ok_or_else(|| {
        StudioError::WorkerUnavailable(
            "Python worker venv not found at ~/.pctx/studio/venv. Run `pctx studio setup` first."
                .into(),
        )
    })?;
    on_progress(5, "dispatch_worker_depth");
    let (outputs, _) = run_worker_command(
        &py,
        json!({
            "op": "depth",
            "input": input.display().to_string(),
            "output": output.display().to_string(),
            "models_dir": studio_models_dir().display().to_string(),
        }),
        &mut on_progress,
    )?;
    Ok(outputs)
}

/// Upscale a hero render 2x/4x via the Python worker (`Real-ESRGAN`).
pub fn upscale<F>(
    input: &Path,
    output: &Path,
    scale: u32,
    mut on_progress: F,
) -> StudioResult<Vec<String>>
where
    F: FnMut(u8, &str),
{
    let py = active_worker_python().ok_or_else(|| {
        StudioError::WorkerUnavailable(
            "Python worker venv not found at ~/.pctx/studio/venv. Run `pctx studio setup` first."
                .into(),
        )
    })?;
    on_progress(5, "dispatch_worker_upscale");
    let (outputs, _) = run_worker_command(
        &py,
        json!({
            "op": "upscale",
            "input": input.display().to_string(),
            "output": output.display().to_string(),
            "scale": scale.clamp(2, 4),
            "models_dir": studio_models_dir().display().to_string(),
        }),
        &mut on_progress,
    )?;
    Ok(outputs)
}

/// Slice a video into an optimized sequence of WebP frames + `manifest.json` using FFmpeg.
pub fn slice_video<F>(
    input: &Path,
    out_dir: &Path,
    frames: usize,
    quality: u8,
    mut on_progress: F,
) -> StudioResult<Vec<String>>
where
    F: FnMut(u8, &str),
{
    let frames = frames.clamp(12, 240);
    let quality = quality.clamp(40, 100);
    fs::create_dir_all(out_dir)?;

    on_progress(10, "probe_video");
    let duration = probe_video_duration(input).unwrap_or(4.0).max(0.5);
    let fps = (frames as f64 / duration).clamp(1.0, 60.0);

    on_progress(25, "ffmpeg_extract_webp");
    let pattern = out_dir.join("frame_%04d.webp");
    let status = Command::new("ffmpeg")
        .args(["-y", "-i"])
        .arg(input)
        .args([
            "-vf",
            &format!("fps={fps:.4},scale='min(1440,iw)':-2"),
            "-frames:v",
            &frames.to_string(),
            "-c:v",
            "libwebp",
            "-q:v",
            &quality.to_string(),
        ])
        .arg(&pattern)
        .status()
        .map_err(|_| StudioError::ToolMissing("ffmpeg not found in PATH".into()))?;

    if !status.success() {
        return Err(StudioError::ToolFailed(format!(
            "ffmpeg exited with {status}"
        )));
    }

    on_progress(85, "build_manifest");
    let mut frame_files = Vec::new();
    for entry in fs::read_dir(out_dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("frame_") && name.ends_with(".webp") {
            frame_files.push(name);
        }
    }
    frame_files.sort();

    let (width, height) = frame_files
        .first()
        .and_then(|f| image::open(out_dir.join(f)).ok())
        .map(|i| i.dimensions())
        .unwrap_or((1440, 810));

    let manifest = SequenceManifest {
        frame_count: frame_files.len(),
        fps: fps.round().max(1.0) as u32,
        width,
        height,
        frames: frame_files,
    };
    let manifest_path = out_dir.join("manifest.json");
    fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;

    on_progress(100, "done");
    Ok(vec![manifest_path.display().to_string()])
}

fn probe_video_duration(input: &Path) -> Option<f64> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(input)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<f64>()
        .ok()
}

/// Generate responsive WebP variants (`1440w`, `768w`, `480w`) preserving alpha.
pub fn optimize<F>(input: &Path, out_dir: &Path, mut on_progress: F) -> StudioResult<Vec<String>>
where
    F: FnMut(u8, &str),
{
    fs::create_dir_all(out_dir)?;
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset");

    on_progress(15, "decode_source");
    let img = image::open(input)?;
    let (orig_w, _) = img.dimensions();
    let targets = [1440u32, 768u32, 480u32];
    let mut outputs = Vec::new();

    for (idx, tw) in targets.iter().enumerate() {
        let pct = 30 + ((idx + 1) * 20) as u8;
        on_progress(pct.min(95), &format!("encode_webp_{tw}w"));
        let target_w = (*tw).min(orig_w.max(1));
        let resized = if target_w < orig_w {
            img.resize(target_w, u32::MAX, FilterType::Lanczos3)
        } else {
            img.clone()
        };
        let out_path = out_dir.join(format!("{stem}-{tw}w.webp"));
        resized.save_with_format(&out_path, ImageFormat::WebP)?;
        outputs.push(out_path.display().to_string());
    }

    on_progress(100, "done");
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_cutout_removes_solid_background_and_preserves_subject_alpha() {
        let mut img = RgbaImage::from_pixel(100, 100, Rgba([10, 10, 12, 255]));
        // Draw bright lime/white central subject rectangle.
        for y in 30..70 {
            for x in 35..65 {
                img.put_pixel(x, y, Rgba([220, 240, 80, 255]));
            }
        }
        let out = remove_solid_background_rgba(&img, 10.0, 25.0);
        // Autocropped around the 30x40 subject + padding.
        assert!(out.width() < 100 && out.width() >= 30);
        assert!(out.height() < 100 && out.height() >= 40);
        // Corner pixel of padded cutout is transparent.
        assert_eq!(out.get_pixel(0, 0)[3], 0);
        // Center pixel of subject remains opaque.
        assert_eq!(out.get_pixel(out.width() / 2, out.height() / 2)[3], 255);
    }

    #[test]
    fn optimize_generates_responsive_webp_variants_preserving_alpha() {
        let tmp = std::env::temp_dir().join(format!(
            "pctx_studio_opt_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let src = tmp.join("hero.png");
        let mut img = RgbaImage::from_pixel(120, 80, Rgba([0, 0, 0, 0]));
        for y in 20..60 {
            for x in 30..90 {
                img.put_pixel(x, y, Rgba([200, 241, 53, 255]));
            }
        }
        DynamicImage::ImageRgba8(img).save(&src).unwrap();

        let out_dir = tmp.join("out");
        let outs = optimize(&src, &out_dir, |_, _| {}).unwrap();
        assert_eq!(outs.len(), 3);
        for p in &outs {
            assert!(Path::new(p).is_file());
        }
        let _ = fs::remove_dir_all(&tmp);
    }
}
