//! Hardware-aware guidance for local models (§56): will this model fit in
//! this machine's GPU memory, only in system RAM, or not at all?
//!
//! Estimates, not promises: weights at the reported or guessed precision
//! plus a fifth for the KV cache and runtime. Shown before the user picks a
//! model, never used to refuse one.

use serde::Serialize;

use crate::discover::ModelInfo;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gpu {
    pub name: String,
    pub vram_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Hardware {
    pub ram_bytes: u64,
    pub gpus: Vec<Gpu>,
    /// Apple silicon: the GPU uses system RAM.
    pub unified_memory: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// Fits the largest GPU's memory.
    Gpu,
    /// Fits shared GPU memory on a unified-memory machine.
    Unified,
    /// Fits only in system RAM: it will run, slowly, on the CPU.
    Cpu,
    TooLarge,
    /// Size unknown and not guessable from the name.
    Unknown,
}

impl Fit {
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Gpu => "fits in GPU memory",
            Self::Unified => "fits in unified memory",
            Self::Cpu => "fits in RAM only (CPU, slow)",
            Self::TooLarge => "too large for this machine",
            Self::Unknown => "size unknown",
        }
    }
}

/// RAM from the OS; NVIDIA GPUs from `nvidia-smi` when it is installed.
pub async fn detect() -> Hardware {
    // Unsupported platforms report no RAM rather than failing.
    let ram_bytes = sysinfo::System::new().map_or(0, |mut sys| {
        sys.refresh_memory();
        sys.total_memory()
    });
    Hardware {
        ram_bytes,
        gpus: nvidia_gpus().await,
        unified_memory: cfg!(all(target_os = "macos", target_arch = "aarch64")),
    }
}

async fn nvidia_gpus() -> Vec<Gpu> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::process::Command::new("nvidia-smi")
            .args([
                "--query-gpu=name,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await;
    match out {
        Ok(Ok(o)) if o.status.success() => parse_nvidia_smi(&String::from_utf8_lossy(&o.stdout)),
        _ => Vec::new(),
    }
}

/// `NVIDIA GeForce RTX 4090, 24564` per line, memory in MiB.
pub fn parse_nvidia_smi(text: &str) -> Vec<Gpu> {
    text.lines()
        .filter_map(|l| {
            let (name, mib) = l.rsplit_once(',')?;
            Some(Gpu {
                name: name.trim().to_owned(),
                vram_bytes: mib.trim().parse::<u64>().ok()? * 1024 * 1024,
            })
        })
        .collect()
}

/// Billions of parameters from "32.8B" or from a name like
/// `qwen2.5-coder:32b` / `llama-3.1-8b-instruct`.
pub fn parameters_billions(m: &ModelInfo) -> Option<f64> {
    let from = |s: &str| -> Option<f64> {
        let s = s.trim().to_ascii_lowercase();
        let n = s.strip_suffix('b')?;
        n.parse::<f64>().ok().filter(|v| *v > 0.0 && *v < 10_000.0)
    };
    if let Some(v) = m.parameters.as_deref().and_then(from) {
        return Some(v);
    }
    let name = m.id.to_ascii_lowercase();
    name.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .filter_map(from)
        // A version like "2.5" has no `b`; take the last size-like token.
        .next_back()
}

/// Bits per weight from a quantization label, e.g. Q4_K_M is about 4.8.
pub fn bits_per_weight(label: &str) -> Option<f64> {
    let l = label.to_ascii_lowercase();
    let table: &[(&str, f64)] = &[
        ("q2", 3.0),
        ("q3", 3.9),
        ("q4", 4.8),
        ("q5", 5.7),
        ("q6", 6.6),
        ("q8", 8.5),
        ("int4", 4.5),
        ("awq", 4.5),
        ("gptq", 4.5),
        ("int8", 8.0),
        ("fp8", 8.0),
        ("f16", 16.0),
        ("fp16", 16.0),
        ("bf16", 16.0),
        ("f32", 32.0),
    ];
    table
        .iter()
        .find(|(k, _)| l.contains(k))
        .map(|(_, bits)| *bits)
}

/// Memory the model needs to run, and whether the precision was guessed.
/// Local GGUF servers default to 4-bit, vLLM to 16-bit.
pub fn needed_bytes(m: &ModelInfo, preset: &str) -> Option<(u64, bool)> {
    const OVERHEAD: f64 = 1.2;
    if let Some(size) = m.size_bytes {
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        return Some(((size as f64 * OVERHEAD) as u64, false));
    }
    let params = parameters_billions(m)?;
    let reported = m
        .quantization
        .as_deref()
        .and_then(bits_per_weight)
        .or_else(|| bits_per_weight(&m.id));
    let guessed = reported.is_none();
    let bits = reported.unwrap_or(if preset == "vllm" { 16.0 } else { 4.8 });
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let bytes = (params * 1e9 * bits / 8.0 * OVERHEAD) as u64;
    Some((bytes, guessed))
}

pub fn fit(hw: &Hardware, needed: Option<u64>) -> Fit {
    let Some(n) = needed else {
        return Fit::Unknown;
    };
    let vram = hw.gpus.iter().map(|g| g.vram_bytes).max().unwrap_or(0);
    if vram >= n {
        Fit::Gpu
    } else if hw.unified_memory && hw.ram_bytes * 3 / 4 >= n {
        // macOS lets the GPU use about three quarters of RAM.
        Fit::Unified
    } else if hw.ram_bytes * 9 / 10 >= n {
        Fit::Cpu
    } else {
        Fit::TooLarge
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn model(id: &str) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            ..ModelInfo::default()
        }
    }

    #[test]
    fn sizes_come_from_reports_or_names() {
        assert_eq!(parameters_billions(&model("qwen2.5-coder:32b")), Some(32.0));
        assert_eq!(
            parameters_billions(&model("llama-3.1-8b-instruct-q4_k_m")),
            Some(8.0)
        );
        assert_eq!(parameters_billions(&model("gpt-oss")), None);
        let reported = ModelInfo {
            parameters: Some("32.8B".into()),
            ..model("x")
        };
        assert_eq!(parameters_billions(&reported), Some(32.8));
        assert_eq!(bits_per_weight("Q4_K_M"), Some(4.8));
        // An 8B at 4.8 bits is about 5.8 GB with overhead, guessed.
        let (b, guessed) = needed_bytes(&model("llama3:8b"), "ollama").expect("size");
        assert!(guessed);
        assert!((5 * GIB..7 * GIB).contains(&b), "{b}");
        // vLLM serves 16-bit weights by default.
        let (b, _) = needed_bytes(&model("Qwen/Qwen3-8B"), "vllm").expect("size");
        assert!(b > 17 * GIB, "{b}");
    }

    #[test]
    fn fit_prefers_gpu_then_unified_then_cpu() {
        let gpu = Hardware {
            ram_bytes: 64 * GIB,
            gpus: vec![Gpu {
                name: "x".into(),
                vram_bytes: 24 * GIB,
            }],
            unified_memory: false,
        };
        assert_eq!(fit(&gpu, Some(20 * GIB)), Fit::Gpu);
        assert_eq!(fit(&gpu, Some(40 * GIB)), Fit::Cpu);
        assert_eq!(fit(&gpu, Some(90 * GIB)), Fit::TooLarge);
        assert_eq!(fit(&gpu, None), Fit::Unknown);
        let mac = Hardware {
            ram_bytes: 64 * GIB,
            gpus: vec![],
            unified_memory: true,
        };
        assert_eq!(fit(&mac, Some(40 * GIB)), Fit::Unified);
        assert_eq!(
            parse_nvidia_smi("NVIDIA GeForce RTX 4090, 24564\n"),
            [Gpu {
                name: "NVIDIA GeForce RTX 4090".into(),
                vram_bytes: 24564 * 1024 * 1024
            }]
        );
    }
}
