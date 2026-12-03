use std::ops::Range;

use image::RgbImage;

#[cfg(any(target_os = "macos", test))]
mod adapter;
#[cfg(target_os = "macos")]
mod isolated;
#[cfg(target_os = "macos")]
mod vision;

#[cfg(target_os = "macos")]
pub use isolated::{run_worker_if_requested, ProcessEngine};

/// Env var used in tests and diagnostics to simulate Vision unavailability deterministically.
pub const FORCE_VISION_UNAVAILABLE_ENV: &str = "PDF_EDITOR_FORCE_VISION_UNAVAILABLE";

/// Capability probe result describing whether Apple Vision OCR is available on this host.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrAvailability {
    pub available: bool,
    pub platform_supported: bool,
    pub os_supported: bool,
    pub compute_supported: bool,
    pub reason: Option<String>,
    pub detail: Option<String>,
}

/// Recognition accuracy/speed mode for Apple Vision OCR.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OcrRecognitionLevel {
    /// Highest-accuracy model; required for Cyrillic/mixed-script fidelity.
    #[default]
    Accurate,
    /// Opt-in fast model (~2x faster on Latin text, lower accuracy on non-Latin scripts).
    Fast,
}

/// Per-request OCR options.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OcrOptions {
    pub recognition_level: OcrRecognitionLevel,
    pub max_dpi: Option<u32>,
}

/// Normalized image coordinates, with (0, 0) at the top-left of the image.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OcrQuad {
    pub top_left: [f32; 2],
    pub top_right: [f32; 2],
    pub bottom_left: [f32; 2],
    pub bottom_right: [f32; 2],
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OcrWord {
    /// UTF-8 byte range into its parent line's text.
    pub byte_range: Range<usize>,
    pub quad: OcrQuad,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OcrLine {
    pub text: String,
    pub confidence: f32,
    pub quad: OcrQuad,
    /// Empty if Vision could not provide geometry for every word in the line.
    pub words: Vec<OcrWord>,
}

#[derive(Debug, thiserror::Error)]
pub enum OcrError {
    #[error("Apple Vision OCR requires macOS")]
    UnsupportedPlatform,
    #[error("none of the requested languages are supported by Vision OCR")]
    NoSupportedLanguages,
    #[error("invalid OCR image size {width} × {height}")]
    InvalidImageSize { width: u32, height: u32 },
    #[error("could not encode the OCR image: {0}")]
    Encode(#[from] image::ImageError),
    #[error("Apple Vision OCR failed: {0}")]
    Vision(String),
}

pub trait OcrEngine {
    fn supported_languages(&self) -> Result<Vec<String>, OcrError>;

    fn availability(&self) -> OcrAvailability {
        probe_vision_availability()
    }

    /// An empty language list lets the OCR engine choose a model automatically.
    fn recognize(&self, image: &RgbImage, languages: &[String]) -> Result<Vec<OcrLine>, OcrError> {
        self.recognize_with_options(image, languages, &OcrOptions::default())
    }

    fn recognize_with_options(
        &self,
        image: &RgbImage,
        languages: &[String],
        _options: &OcrOptions,
    ) -> Result<Vec<OcrLine>, OcrError> {
        self.recognize(image, languages)
    }

    /// As [`OcrEngine::recognize_with_options`], giving up once `cancelled` is set. An engine
    /// that cannot interrupt its work runs to the end.
    fn recognize_cancellable(
        &self,
        image: &RgbImage,
        languages: &[String],
        options: &OcrOptions,
        _cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<OcrLine>, OcrError> {
        self.recognize_with_options(image, languages, options)
    }
}

/// Probes compile-time and runtime Apple Vision OCR availability without triggering
/// model downloads or compilation. Respects `PDF_EDITOR_FORCE_VISION_UNAVAILABLE`.
pub fn probe_vision_availability() -> OcrAvailability {
    if let Ok(raw) = std::env::var(FORCE_VISION_UNAVAILABLE_ENV) {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !trimmed.is_empty() && lower != "0" && lower != "false" {
            let platform = cfg!(target_os = "macos");
            return match lower.as_str() {
                "platform" => OcrAvailability {
                    available: false,
                    platform_supported: false,
                    os_supported: false,
                    compute_supported: false,
                    reason: Some("unsupported_platform".into()),
                    detail: Some("Apple Vision OCR requires macOS (simulated).".into()),
                },
                "os" => OcrAvailability {
                    available: false,
                    platform_supported: platform,
                    os_supported: false,
                    compute_supported: false,
                    reason: Some("unsupported_os".into()),
                    detail: Some(
                        "macOS 14.0 or newer is required for Apple Vision OCR (simulated).".into(),
                    ),
                },
                "compute" => OcrAvailability {
                    available: false,
                    platform_supported: platform,
                    os_supported: platform,
                    compute_supported: false,
                    reason: Some("unsupported_compute".into()),
                    detail: Some(
                        "No compatible Apple Vision compute device is available (simulated)."
                            .into(),
                    ),
                },
                "1" | "true" => OcrAvailability {
                    available: false,
                    platform_supported: platform,
                    os_supported: false,
                    compute_supported: false,
                    reason: Some("vision_unavailable".into()),
                    detail: Some(
                        "Apple Vision OCR is disabled via PDF_EDITOR_FORCE_VISION_UNAVAILABLE."
                            .into(),
                    ),
                },
                _ => OcrAvailability {
                    available: false,
                    platform_supported: platform,
                    os_supported: platform,
                    compute_supported: false,
                    reason: Some("vision_unavailable".into()),
                    detail: Some(trimmed.to_owned()),
                },
            };
        }
    }

    #[cfg(target_os = "macos")]
    {
        vision::probe_platform_vision_availability()
    }
    #[cfg(not(target_os = "macos"))]
    {
        OcrAvailability {
            available: false,
            platform_supported: false,
            os_supported: false,
            compute_supported: false,
            reason: Some("unsupported_platform".into()),
            detail: Some("Apple Vision OCR requires macOS.".into()),
        }
    }
}

pub(crate) fn unavailable_error(avail: OcrAvailability) -> OcrError {
    if !avail.platform_supported {
        OcrError::UnsupportedPlatform
    } else {
        OcrError::Vision(
            avail
                .detail
                .or(avail.reason)
                .unwrap_or_else(|| "Apple Vision OCR is unavailable".into()),
        )
    }
}

/// Synchronous Apple Vision OCR. Call from an OCR worker.
#[derive(Default)]
pub struct VisionEngine;

#[cfg(not(target_os = "macos"))]
impl VisionEngine {
    pub fn new() -> Self {
        Self
    }

    pub fn with_program(_program: std::path::PathBuf) -> Self {
        Self
    }

    pub fn with_timeout(self, _timeout: std::time::Duration) -> Self {
        self
    }
}

#[cfg(not(target_os = "macos"))]
impl OcrEngine for VisionEngine {
    fn supported_languages(&self) -> Result<Vec<String>, OcrError> {
        Err(unavailable_error(self.availability()))
    }

    fn availability(&self) -> OcrAvailability {
        probe_vision_availability()
    }

    fn recognize(&self, _: &RgbImage, _: &[String]) -> Result<Vec<OcrLine>, OcrError> {
        Err(unavailable_error(self.availability()))
    }

    fn recognize_with_options(
        &self,
        _: &RgbImage,
        _: &[String],
        _: &OcrOptions,
    ) -> Result<Vec<OcrLine>, OcrError> {
        Err(unavailable_error(self.availability()))
    }
}

/// Recognition in a worker process; see `isolated` for why. Not available off macOS.
#[cfg(not(target_os = "macos"))]
pub type ProcessEngine = VisionEngine;

/// Always `false` off macOS: there is no recognition worker to run.
#[cfg(not(target_os = "macos"))]
pub fn run_worker_if_requested() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    pub(crate) static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn options_and_availability_serde_match_contract() {
        let opts = OcrOptions::default();
        assert_eq!(opts.recognition_level, OcrRecognitionLevel::Accurate);
        assert_eq!(opts.max_dpi, None);
        let json = serde_json::to_string(&opts).unwrap();
        assert_eq!(json, r#"{"recognitionLevel":"accurate","maxDpi":null}"#);

        let fast: OcrOptions =
            serde_json::from_str(r#"{"recognitionLevel":"fast","maxDpi":150}"#).unwrap();
        assert_eq!(fast.recognition_level, OcrRecognitionLevel::Fast);
        assert_eq!(fast.max_dpi, Some(150));

        let empty_opts: OcrOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(empty_opts, OcrOptions::default());

        let avail = OcrAvailability {
            available: false,
            platform_supported: true,
            os_supported: false,
            compute_supported: false,
            reason: Some("unsupported_os".into()),
            detail: Some("macOS 14.0+ required".into()),
        };
        let avail_json = serde_json::to_string(&avail).unwrap();
        assert!(avail_json.contains("\"platformSupported\":true"));
        assert!(avail_json.contains("\"osSupported\":false"));
        assert!(avail_json.contains("\"computeSupported\":false"));
    }

    #[test]
    fn force_vision_unavailable_override_reports_structured_states() {
        let _guard = ENV_LOCK.lock().unwrap();
        struct ResetEnv;
        impl Drop for ResetEnv {
            fn drop(&mut self) {
                std::env::remove_var(FORCE_VISION_UNAVAILABLE_ENV);
            }
        }
        let _reset = ResetEnv;

        std::env::set_var(FORCE_VISION_UNAVAILABLE_ENV, "platform");
        let p = probe_vision_availability();
        assert!(!p.available);
        assert!(!p.platform_supported);
        assert!(!p.os_supported);
        assert!(!p.compute_supported);
        assert_eq!(p.reason.as_deref(), Some("unsupported_platform"));

        std::env::set_var(FORCE_VISION_UNAVAILABLE_ENV, "os");
        let o = probe_vision_availability();
        assert!(!o.available);
        assert_eq!(o.platform_supported, cfg!(target_os = "macos"));
        assert!(!o.os_supported);
        assert!(!o.compute_supported);
        assert_eq!(o.reason.as_deref(), Some("unsupported_os"));

        std::env::set_var(FORCE_VISION_UNAVAILABLE_ENV, "compute");
        let c = probe_vision_availability();
        assert!(!c.available);
        assert_eq!(c.platform_supported, cfg!(target_os = "macos"));
        assert_eq!(c.os_supported, cfg!(target_os = "macos"));
        assert!(!c.compute_supported);
        assert_eq!(c.reason.as_deref(), Some("unsupported_compute"));

        std::env::set_var(FORCE_VISION_UNAVAILABLE_ENV, "1");
        let one = probe_vision_availability();
        assert!(!one.available);
        assert_eq!(one.reason.as_deref(), Some("vision_unavailable"));

        std::env::set_var(FORCE_VISION_UNAVAILABLE_ENV, "custom reason detail");
        let custom = probe_vision_availability();
        assert!(!custom.available);
        assert_eq!(custom.detail.as_deref(), Some("custom reason detail"));

        std::env::set_var(FORCE_VISION_UNAVAILABLE_ENV, "0");
        let cleared = probe_vision_availability();
        assert_eq!(cleared.platform_supported, cfg!(target_os = "macos"));
    }
}
