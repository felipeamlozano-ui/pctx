use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::fs;
use tracing::debug;

/// Memory threshold (in MiB) below which a host is classified as `Modest`.
pub const MODEST_RAM_THRESHOLD_MB: u64 = 8 * 1024;
/// Memory threshold (in MiB) required (alongside AVX2/NEON) for `MidRange`.
pub const MIDRANGE_RAM_THRESHOLD_MB: u64 = 12 * 1024;
/// Free VRAM threshold (in MiB) required for `DedicatedGpu`.
pub const DEDICATED_GPU_VRAM_FREE_MB: u64 = 4 * 1024;

/// Hardware capability tier used to select sidecar model layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareProfile {
    /// RAM <= 8 GB or no dedicated GPU and insufficient RAM/SIMD for mid-range.
    Modest,
    /// 12–16+ GB RAM with AVX2/AVX-512/NEON and no qualifying dedicated GPU.
    MidRange,
    /// Dedicated GPU with >= 4 GB free VRAM.
    DedicatedGpu,
}

impl std::fmt::Display for HardwareProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HardwareProfile::Modest => write!(f, "modest"),
            HardwareProfile::MidRange => write!(f, "mid_range"),
            HardwareProfile::DedicatedGpu => write!(f, "dedicated_gpu"),
        }
    }
}

/// Detected (or synthetic, for testing) host hardware attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareInfo {
    pub total_ram_mb: u64,
    pub free_ram_mb: u64,
    pub cpu_cores: usize,
    pub avx2: bool,
    pub avx512: bool,
    pub neon: bool,
    pub gpu_name: Option<String>,
    pub gpu_vram_total_mb: u64,
    pub gpu_vram_free_mb: u64,
}

impl Default for HardwareInfo {
    fn default() -> Self {
        Self {
            total_ram_mb: 0,
            free_ram_mb: 0,
            cpu_cores: 1,
            avx2: false,
            avx512: false,
            neon: false,
            gpu_name: None,
            gpu_vram_total_mb: 0,
            gpu_vram_free_mb: 0,
        }
    }
}

impl HardwareInfo {
    /// Returns true if the CPU supports modern vector extensions (AVX2, AVX-512, or NEON).
    pub fn has_simd_accel(&self) -> bool {
        self.avx2 || self.avx512 || self.neon
    }
}

/// Actionable model stack recommendation produced by `pctx probe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeRecommendation {
    pub profile: HardwareProfile,
    pub hardware: HardwareInfo,
    pub layer1_enabled: bool,
    pub embedding_model: String,
    pub reranker_model: String,
    pub slm_model: Option<String>,
    pub slm_lazy: bool,
    pub gpu_offload: bool,
    pub estimated_ram_mb: u64,
    pub estimated_vram_mb: u64,
    pub summary: String,
}

impl ProbeRecommendation {
    /// Serialize this recommendation as pretty JSON (e.g. for `pctx probe --json`).
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

/// Classify a host's [`HardwareInfo`] into a [`ProbeRecommendation`].
pub fn classify_hardware(info: &HardwareInfo) -> ProbeRecommendation {
    if info.gpu_vram_free_mb >= DEDICATED_GPU_VRAM_FREE_MB {
        return ProbeRecommendation {
            profile: HardwareProfile::DedicatedGpu,
            hardware: info.clone(),
            layer1_enabled: true,
            embedding_model: "multilingual-e5-small".to_string(),
            reranker_model: "minilm-reranker".to_string(),
            slm_model: Some("gemma-3-1b-q4".to_string()),
            slm_lazy: true,
            gpu_offload: true,
            estimated_ram_mb: 160,
            estimated_vram_mb: 850,
            summary: "DedicatedGpu: Layer 1 + e5-small + MiniLM Reranker + Gemma 3 1B Q4 GPU offload lazy (~850 MB VRAM)".to_string(),
        };
    }

    if info.total_ram_mb >= MIDRANGE_RAM_THRESHOLD_MB && info.has_simd_accel() {
        return ProbeRecommendation {
            profile: HardwareProfile::MidRange,
            hardware: info.clone(),
            layer1_enabled: true,
            embedding_model: "multilingual-e5-small".to_string(),
            reranker_model: "minilm-reranker".to_string(),
            slm_model: Some("smollm2-360m-q4".to_string()),
            slm_lazy: true,
            gpu_offload: false,
            estimated_ram_mb: 380,
            estimated_vram_mb: 0,
            summary: "MidRange: Layer 1 + multilingual-e5-small (ONNX) + MiniLM Reranker + SmolLM2-360M Q4 CPU lazy (~380 MB RAM)".to_string(),
        };
    }

    ProbeRecommendation {
        profile: HardwareProfile::Modest,
        hardware: info.clone(),
        layer1_enabled: true,
        embedding_model: "model2vec".to_string(),
        reranker_model: "minilm-reranker".to_string(),
        slm_model: None,
        slm_lazy: false,
        gpu_offload: false,
        estimated_ram_mb: 55,
        estimated_vram_mb: 0,
        summary: "Modest: Layer 1 + Model2Vec (~15 MB) + MiniLM Reranker (~23 MB), Layer 3 disabled (~45-60 MB RAM)".to_string(),
    }
}

/// Probe the current system without panicking and return a [`ProbeRecommendation`].
///
/// - Linux: reads `/proc/meminfo`, `/proc/cpuinfo`, and optionally `nvidia-smi`.
/// - Windows: queries Win32 `GlobalMemoryStatusEx`, runtime CPU SIMD feature flags,
///   and `nvidia-smi` (with a short-timeout `Win32_VideoController` fallback).
/// - Other platforms: uses `available_parallelism` and runtime SIMD feature flags.
pub fn probe_system() -> ProbeRecommendation {
    let mut info = HardwareInfo {
        cpu_cores: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1),
        ..HardwareInfo::default()
    };

    #[cfg(target_os = "linux")]
    {
        if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
            let (total_mb, free_mb) = parse_meminfo(&meminfo);
            info.total_ram_mb = total_mb;
            info.free_ram_mb = free_mb;
        }
        if let Ok(cpuinfo) = fs::read_to_string("/proc/cpuinfo") {
            let (avx2, avx512, neon) = parse_cpuinfo_simd(&cpuinfo);
            info.avx2 = avx2;
            info.avx512 = avx512;
            info.neon = neon;
        }
        if let Some((name, total_mb, free_mb)) = probe_nvidia_smi() {
            info.gpu_name = Some(name);
            info.gpu_vram_total_mb = total_mb;
            info.gpu_vram_free_mb = free_mb;
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some((total_mb, free_mb)) = windows_memory_mb() {
            info.total_ram_mb = total_mb;
            info.free_ram_mb = free_mb;
        }
        let (avx2, avx512, neon) = detect_runtime_simd();
        info.avx2 = avx2;
        info.avx512 = avx512;
        info.neon = neon;

        if let Some((name, total_mb, free_mb)) = probe_nvidia_smi().or_else(probe_windows_gpu_cim) {
            info.gpu_name = Some(name);
            info.gpu_vram_total_mb = total_mb;
            info.gpu_vram_free_mb = free_mb;
        }
    }

    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    {
        let (avx2, avx512, neon) = detect_runtime_simd();
        info.avx2 = avx2;
        info.avx512 = avx512;
        info.neon = neon;
    }

    debug!(
        total_ram_mb = info.total_ram_mb,
        free_ram_mb = info.free_ram_mb,
        cpu_cores = info.cpu_cores,
        avx2 = info.avx2,
        avx512 = info.avx512,
        neon = info.neon,
        gpu = ?info.gpu_name,
        gpu_vram_total_mb = info.gpu_vram_total_mb,
        gpu_vram_free_mb = info.gpu_vram_free_mb,
        "system hardware probe completed"
    );

    classify_hardware(&info)
}

#[cfg(not(target_os = "linux"))]
fn detect_runtime_simd() -> (bool, bool, bool) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        (
            std::arch::is_x86_feature_detected!("avx2"),
            std::arch::is_x86_feature_detected!("avx512f"),
            false,
        )
    }
    #[cfg(target_arch = "aarch64")]
    {
        (
            false,
            false,
            std::arch::is_aarch64_feature_detected!("neon"),
        )
    }
    #[cfg(all(
        not(target_arch = "x86"),
        not(target_arch = "x86_64"),
        not(target_arch = "aarch64")
    ))]
    {
        (false, false, false)
    }
}

#[cfg(target_os = "windows")]
fn windows_memory_mb() -> Option<(u64, u64)> {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };

    // SAFETY: `status` is properly initialized with `dw_length` set to its exact size.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return None;
    }
    const MIB: u64 = 1024 * 1024;
    Some((status.ull_total_phys / MIB, status.ull_avail_phys / MIB))
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn run_command_with_timeout(
    program: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut out = String::new();
                if let Some(mut stdout) = child.stdout.take() {
                    let _ = stdout.read_to_string(&mut out);
                }
                return Some(out);
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn probe_nvidia_smi() -> Option<(String, u64, u64)> {
    let out = run_command_with_timeout(
        "nvidia-smi",
        &[
            "--query-gpu=name,memory.total,memory.free",
            "--format=csv,noheader,nounits",
        ],
        std::time::Duration::from_millis(2000),
    )?;
    parse_nvidia_smi_csv(&out)
}

#[cfg(target_os = "windows")]
fn probe_windows_gpu_cim() -> Option<(String, u64, u64)> {
    let out = run_command_with_timeout(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-CimInstance Win32_VideoController | ForEach-Object { \"$($_.Name)|$($_.AdapterRAM)\" }",
        ],
        std::time::Duration::from_millis(3000),
    )?;
    parse_windows_gpu_cim(&out)
}

/// Parse `nvidia-smi --query-gpu=name,memory.total,memory.free --format=csv,noheader,nounits`.
/// Picks the GPU with the highest free VRAM when multiple adapters are reported.
pub fn parse_nvidia_smi_csv(content: &str) -> Option<(String, u64, u64)> {
    let mut best: Option<(String, u64, u64)> = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(3, ',');
        let name = parts.next()?.trim();
        let total_mb = parts.next()?.trim().parse::<u64>().ok()?;
        let free_mb = parts.next()?.trim().parse::<u64>().ok()?;
        if name.is_empty() {
            continue;
        }
        match &best {
            Some((_, _, best_free)) if *best_free >= free_mb => {}
            _ => best = Some((name.to_string(), total_mb, free_mb)),
        }
    }
    best
}

/// Parse `Name|AdapterRAM` lines emitted by `Win32_VideoController`.
/// `AdapterRAM` is reported in bytes (and capped at 4 GiB by WMI).
/// Ignores virtual/basic display adapters and conservatively estimates free VRAM
/// as 0 when dedicated VRAM cannot be confirmed beyond WMI limits.
pub fn parse_windows_gpu_cim(content: &str) -> Option<(String, u64, u64)> {
    const MIB: u64 = 1024 * 1024;
    let mut best: Option<(String, u64, u64)> = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (name_raw, ram_raw) = trimmed.split_once('|')?;
        let name = name_raw.trim();
        if name.is_empty() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower.contains("microsoft basic") || lower.contains("remote desktop") {
            continue;
        }
        let ram_bytes = ram_raw.trim().parse::<u64>().unwrap_or(0);
        let total_mb = ram_bytes / MIB;
        // WMI reports total adapter RAM only (not free VRAM). Avoid misclassifying
        // integrated GPUs (e.g. Intel UHD / AMD Vega sharing system RAM) as DedicatedGpu.
        let is_discrete = (lower.contains("nvidia")
            || lower.contains("geforce")
            || lower.contains("quadro")
            || lower.contains("radeon rx")
            || lower.contains("arc a"))
            && total_mb >= DEDICATED_GPU_VRAM_FREE_MB;
        let est_free_mb = if is_discrete { total_mb } else { 0 };
        match &best {
            Some((_, best_total, _)) if *best_total >= total_mb => {}
            _ => best = Some((name.to_string(), total_mb, est_free_mb)),
        }
    }
    best
}

/// Parse Linux `/proc/meminfo` contents into `(total_mb, free_mb)`.
pub fn parse_meminfo(content: &str) -> (u64, u64) {
    let mut total_kb: u64 = 0;
    let mut avail_kb: Option<u64> = None;
    let mut free_kb: u64 = 0;

    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = parse_kb_value(rest).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = parse_kb_value(rest);
        } else if let Some(rest) = line.strip_prefix("MemFree:") {
            free_kb = parse_kb_value(rest).unwrap_or(0);
        }
    }

    let usable_free_kb = avail_kb.unwrap_or(free_kb);
    (total_kb / 1024, usable_free_kb / 1024)
}

fn parse_kb_value(raw: &str) -> Option<u64> {
    raw.split_whitespace().next()?.parse::<u64>().ok()
}

/// Parse Linux `/proc/cpuinfo` contents into `(avx2, avx512, neon)`.
pub fn parse_cpuinfo_simd(content: &str) -> (bool, bool, bool) {
    let mut avx2 = false;
    let mut avx512 = false;
    let mut neon = false;

    for line in content.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some((_, rhs)) = lower.split_once(':') {
            if lower.starts_with("flags") || lower.starts_with("features") {
                for tok in rhs.split_whitespace() {
                    if tok == "avx2" {
                        avx2 = true;
                    } else if tok.starts_with("avx512") {
                        avx512 = true;
                    } else if tok == "neon" || tok == "asimd" {
                        neon = true;
                    }
                }
            }
        }
    }

    (avx2, avx512, neon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_modest_when_ram_le_8gb_without_gpu() {
        let info = HardwareInfo {
            total_ram_mb: 8 * 1024,
            free_ram_mb: 3 * 1024,
            cpu_cores: 4,
            avx2: true,
            ..HardwareInfo::default()
        };
        let rec = classify_hardware(&info);
        assert_eq!(rec.profile, HardwareProfile::Modest);
        assert!(rec.layer1_enabled);
        assert_eq!(rec.embedding_model, "model2vec");
        assert_eq!(rec.reranker_model, "minilm-reranker");
        assert!(rec.slm_model.is_none());
        assert!(!rec.gpu_offload);
        assert!((45..=60).contains(&rec.estimated_ram_mb));
    }

    #[test]
    fn classifies_modest_when_high_ram_without_simd_or_gpu() {
        let info = HardwareInfo {
            total_ram_mb: 16 * 1024,
            free_ram_mb: 8 * 1024,
            cpu_cores: 4,
            avx2: false,
            avx512: false,
            neon: false,
            ..HardwareInfo::default()
        };
        let rec = classify_hardware(&info);
        assert_eq!(rec.profile, HardwareProfile::Modest);
        assert!(rec.slm_model.is_none());
    }

    #[test]
    fn classifies_midrange_with_12_to_16gb_ram_and_avx2() {
        let info = HardwareInfo {
            total_ram_mb: 16 * 1024,
            free_ram_mb: 10 * 1024,
            cpu_cores: 8,
            avx2: true,
            ..HardwareInfo::default()
        };
        let rec = classify_hardware(&info);
        assert_eq!(rec.profile, HardwareProfile::MidRange);
        assert_eq!(rec.embedding_model, "multilingual-e5-small");
        assert_eq!(rec.reranker_model, "minilm-reranker");
        assert_eq!(rec.slm_model.as_deref(), Some("smollm2-360m-q4"));
        assert!(rec.slm_lazy);
        assert!(!rec.gpu_offload);
        assert_eq!(rec.estimated_ram_mb, 380);
    }

    #[test]
    fn classifies_midrange_with_12gb_ram_and_neon() {
        let info = HardwareInfo {
            total_ram_mb: 12 * 1024,
            free_ram_mb: 6 * 1024,
            cpu_cores: 8,
            neon: true,
            ..HardwareInfo::default()
        };
        let rec = classify_hardware(&info);
        assert_eq!(rec.profile, HardwareProfile::MidRange);
        assert!(rec.slm_lazy);
    }

    #[test]
    fn classifies_dedicated_gpu_when_free_vram_ge_4gb() {
        let info = HardwareInfo {
            total_ram_mb: 32 * 1024,
            free_ram_mb: 20 * 1024,
            cpu_cores: 16,
            avx2: true,
            gpu_name: Some("RTX 4060".to_string()),
            gpu_vram_total_mb: 8 * 1024,
            gpu_vram_free_mb: 6 * 1024,
            ..HardwareInfo::default()
        };
        let rec = classify_hardware(&info);
        assert_eq!(rec.profile, HardwareProfile::DedicatedGpu);
        assert_eq!(rec.embedding_model, "multilingual-e5-small");
        assert_eq!(rec.reranker_model, "minilm-reranker");
        assert_eq!(rec.slm_model.as_deref(), Some("gemma-3-1b-q4"));
        assert!(rec.slm_lazy);
        assert!(rec.gpu_offload);
        assert_eq!(rec.estimated_vram_mb, 850);

        let json = serde_json::to_string(&rec).expect("serialize probe recommendation");
        let parsed: ProbeRecommendation =
            serde_json::from_str(&json).expect("deserialize probe recommendation");
        assert_eq!(parsed, rec);
    }

    #[test]
    fn parses_linux_meminfo_and_cpuinfo() {
        let meminfo = "MemTotal:       16384000 kB\nMemFree:         2048000 kB\nMemAvailable:   10240000 kB\n";
        assert_eq!(parse_meminfo(meminfo), (16000, 10000));

        let cpuinfo_x86 = "flags\t\t: fpu vme sse4_2 avx2 avx512f\n";
        assert_eq!(parse_cpuinfo_simd(cpuinfo_x86), (true, true, false));

        let cpuinfo_arm = "Features\t: fp asimd evtstrm\n";
        assert_eq!(parse_cpuinfo_simd(cpuinfo_arm), (false, false, true));
    }

    #[test]
    fn parses_nvidia_smi_and_windows_cim_gpu_outputs() {
        let smi = "NVIDIA GeForce RTX 3060, 12288, 9500\nNVIDIA T400, 4096, 3200\n";
        let (name, total, free) = parse_nvidia_smi_csv(smi).expect("parse nvidia-smi");
        assert_eq!(name, "NVIDIA GeForce RTX 3060");
        assert_eq!(total, 12288);
        assert_eq!(free, 9500);

        let cim_igpu = "Microsoft Basic Display Adapter|0\nAMD Radeon(TM) Graphics|536870912\n";
        let (name, total, free) = parse_windows_gpu_cim(cim_igpu).expect("parse cim igpu");
        assert_eq!(name, "AMD Radeon(TM) Graphics");
        assert_eq!(total, 512);
        assert_eq!(free, 0);

        let cim_dgpu = "AMD Radeon RX 6600|4293918720\n";
        let (name, total, free) = parse_windows_gpu_cim(cim_dgpu).expect("parse cim dgpu");
        assert_eq!(name, "AMD Radeon RX 6600");
        assert!(total >= 4095);
        assert_eq!(free, 0); // 4293918720 / 1 MiB = 4095 < 4096 threshold without nvidia-smi

        let cim_dgpu_full = "NVIDIA GeForce RTX 4060|8589934592\n";
        let (name, total, free) = parse_windows_gpu_cim(cim_dgpu_full).expect("parse cim full");
        assert_eq!(name, "NVIDIA GeForce RTX 4060");
        assert_eq!(total, 8192);
        assert_eq!(free, 8192);
    }

    #[test]
    fn probe_system_runs_without_panicking() {
        let rec = probe_system();
        assert!(rec.layer1_enabled);
        assert!(rec.hardware.cpu_cores >= 1);
        #[cfg(target_os = "windows")]
        assert!(
            rec.hardware.total_ram_mb > 0,
            "Windows RAM probe should return > 0 MiB"
        );
    }
}
