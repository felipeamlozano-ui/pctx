//! Hardware & toolchain doctor for **pctx Studio**.
//!
//! Combines `pctx_sidecar::probe::probe_system()` with studio tool probes:
//! Python (`python3`/`python`), isolated venv (`~/.pctx/studio/venv`), GPU/VRAM
//! via the Python worker (when available), `ffmpeg`, `blender`, and optional
//! ComfyUI endpoint at `127.0.0.1:8188`.

use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use pctx_sidecar::probe::{probe_system, HardwareProfile, ProbeRecommendation};
use serde::{Deserialize, Serialize};

use crate::worker::{
    find_system_python, probe_worker_gpu, studio_models_dir, studio_venv_dir, venv_python_path,
    WorkerProbeInfo,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioHardwareTier {
    /// CUDA GPU with >= 8 GB VRAM (BiRefNet FP16, Depth Anything V2 Base, Real-ESRGAN, FFmpeg).
    UltraCuda,
    /// 4–6 GB GPU or modern CPU + ONNX runtime (BiRefNet-Lite/RMBG ONNX, Depth Anything V2 Small, FFmpeg).
    BalancedGpuOrOnnx,
    /// Pure Rust solid-background cutout fallback + optional FFmpeg CLI.
    RustFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAvailability {
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioDoctorReport {
    pub tier: StudioHardwareTier,
    pub sidecar_profile: HardwareProfile,
    pub sidecar_probe: ProbeRecommendation,
    pub python: ToolAvailability,
    pub venv_dir: String,
    pub venv_ready: bool,
    pub models_dir: String,
    pub cached_models: Vec<String>,
    pub gpu_backend: Option<String>,
    pub gpu_name: Option<String>,
    pub vram_total_mb: Option<u64>,
    pub vram_free_mb: Option<u64>,
    pub onnx_providers: Vec<String>,
    pub ffmpeg: ToolAvailability,
    pub blender: ToolAvailability,
    pub comfyui_online: bool,
    pub comfyui_url: String,
    pub capabilities: Vec<String>,
    pub recommendations: Vec<String>,
}

fn check_tool(bin: &str, version_flag: &str) -> ToolAvailability {
    let Ok(output) = Command::new(bin).arg(version_flag).output() else {
        return ToolAvailability {
            available: false,
            path: None,
            version: None,
        };
    };
    if !output.status.success() {
        return ToolAvailability {
            available: false,
            path: Some(bin.to_string()),
            version: None,
        };
    }
    let text = if !output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stdout).to_string()
    } else {
        String::from_utf8_lossy(&output.stderr).to_string()
    };
    let first_line = text.lines().next().map(|l| l.trim().to_string());
    ToolAvailability {
        available: true,
        path: Some(bin.to_string()),
        version: first_line,
    }
}

fn check_comfyui(addr_str: &str) -> bool {
    let Ok(addr) = addr_str.parse::<SocketAddr>() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

pub fn classify_studio_tier(
    venv_ready: bool,
    sidecar_profile: HardwareProfile,
    worker: Option<&WorkerProbeInfo>,
) -> StudioHardwareTier {
    if !venv_ready {
        return StudioHardwareTier::RustFallback;
    }

    if let Some(w) = worker {
        let is_cuda = w
            .gpu_backend
            .as_deref()
            .map(|b| b.eq_ignore_ascii_case("cuda"))
            .unwrap_or(false);
        let vram_mb = w.vram_total_mb.unwrap_or(0);
        if is_cuda && vram_mb >= 8 * 1024 {
            return StudioHardwareTier::UltraCuda;
        }
        if !w.onnx_providers.is_empty() || w.gpu_backend.is_some() {
            return StudioHardwareTier::BalancedGpuOrOnnx;
        }
    }

    match sidecar_profile {
        HardwareProfile::DedicatedGpu => StudioHardwareTier::UltraCuda,
        HardwareProfile::MidRange => StudioHardwareTier::BalancedGpuOrOnnx,
        HardwareProfile::Modest => StudioHardwareTier::BalancedGpuOrOnnx,
    }
}

pub fn probe_studio() -> StudioDoctorReport {
    let sidecar_probe = probe_system();
    let sidecar_profile = sidecar_probe.profile;

    let sys_python = find_system_python();
    let python = match sys_python {
        Some(bin) => check_tool(&bin, "--version"),
        None => ToolAvailability {
            available: false,
            path: None,
            version: None,
        },
    };

    let venv_dir = studio_venv_dir();
    let venv_py = venv_python_path(&venv_dir);
    let venv_ready = venv_py.is_file();

    let worker_info = if venv_ready {
        probe_worker_gpu(&venv_py).ok()
    } else {
        None
    };

    let models_dir = studio_models_dir();
    let cached_models = worker_info
        .as_ref()
        .map(|w| w.cached_models.clone())
        .unwrap_or_else(|| list_cached_models(&models_dir));

    let tier = classify_studio_tier(venv_ready, sidecar_profile, worker_info.as_ref());
    let ffmpeg = check_tool("ffmpeg", "-version");
    let blender = check_tool("blender", "--version");
    let comfyui_online = check_comfyui("127.0.0.1:8188");

    let mut capabilities = vec![
        "cutout_rust_fallback".to_string(),
        "optimize_webp".to_string(),
    ];
    let mut recommendations = Vec::new();

    if ffmpeg.available {
        capabilities.push("slice_video".to_string());
    } else {
        recommendations.push("Install ffmpeg to enable `pctx studio slice-video`.".to_string());
    }

    match tier {
        StudioHardwareTier::UltraCuda => {
            capabilities.extend([
                "birefnet_fp16".into(),
                "depth_anything_v2_base".into(),
                "realesrgan_upscale".into(),
            ]);
        }
        StudioHardwareTier::BalancedGpuOrOnnx => {
            capabilities.extend([
                "birefnet_lite_onnx".into(),
                "depth_anything_v2_small".into(),
            ]);
        }
        StudioHardwareTier::RustFallback => {
            if python.available {
                recommendations.push(
                    "Run `pctx studio setup` to create ~/.pctx/studio/venv for SOTA cutout/depth models."
                        .to_string(),
                );
            } else {
                recommendations.push(
                    "Install Python 3.10+ and run `pctx studio setup` to unlock neural cutout/depth."
                        .to_string(),
                );
            }
        }
    }

    if blender.available {
        capabilities.push("blender_cli".to_string());
    }
    if comfyui_online {
        capabilities.push("comfyui_local".to_string());
    }

    StudioDoctorReport {
        tier,
        sidecar_profile,
        sidecar_probe,
        python,
        venv_dir: venv_dir.display().to_string(),
        venv_ready,
        models_dir: models_dir.display().to_string(),
        cached_models,
        gpu_backend: worker_info.as_ref().and_then(|w| w.gpu_backend.clone()),
        gpu_name: worker_info.as_ref().and_then(|w| w.gpu_name.clone()),
        vram_total_mb: worker_info.as_ref().and_then(|w| w.vram_total_mb),
        vram_free_mb: worker_info.as_ref().and_then(|w| w.vram_free_mb),
        onnx_providers: worker_info
            .as_ref()
            .map(|w| w.onnx_providers.clone())
            .unwrap_or_default(),
        ffmpeg,
        blender,
        comfyui_online,
        comfyui_url: "http://127.0.0.1:8188".to_string(),
        capabilities,
        recommendations,
    }
}

fn list_cached_models(dir: &PathBuf) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            out.push(name.to_string());
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_tiers_deterministically() {
        assert_eq!(
            classify_studio_tier(false, HardwareProfile::DedicatedGpu, None),
            StudioHardwareTier::RustFallback
        );
        let cuda_info = WorkerProbeInfo {
            gpu_backend: Some("cuda".into()),
            gpu_name: Some("RTX 4090".into()),
            vram_total_mb: Some(24576),
            vram_free_mb: Some(22000),
            onnx_providers: vec!["CUDAExecutionProvider".into()],
            cached_models: vec![],
        };
        assert_eq!(
            classify_studio_tier(true, HardwareProfile::MidRange, Some(&cuda_info)),
            StudioHardwareTier::UltraCuda
        );
        let onnx_info = WorkerProbeInfo {
            gpu_backend: None,
            gpu_name: None,
            vram_total_mb: None,
            vram_free_mb: None,
            onnx_providers: vec!["CPUExecutionProvider".into()],
            cached_models: vec![],
        };
        assert_eq!(
            classify_studio_tier(true, HardwareProfile::Modest, Some(&onnx_info)),
            StudioHardwareTier::BalancedGpuOrOnnx
        );
    }
}
