//! Public types of the compress crate: settings, targets, limits and the report.

use serde::{Deserialize, Serialize};

/// One megabyte is 1,048,576 bytes everywhere.
pub const MB: u64 = 1_048_576;

/// (dpi, JPEG quality) rungs, gentle to aggressive.
pub const LADDER: [(u32, u8); 5] = [(300, 85), (220, 75), (150, 62), (120, 50), (96, 40)];

/// What one compression pass does. `image_dpi: None` leaves images untouched
/// (the lossless pass) and `jpeg_quality` is then ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub image_dpi: Option<u32>,
    pub jpeg_quality: u8,
    pub strip_metadata: bool,
    pub remove_unused: bool,
    pub recompress_streams: bool,
}

impl Settings {
    /// Lossless only: images are not touched.
    pub fn lossless() -> Settings {
        Settings {
            image_dpi: None,
            jpeg_quality: 100,
            strip_metadata: true,
            remove_unused: true,
            recompress_streams: true,
        }
    }

    /// One ladder rung: images are recompressed at `quality`, resampled above `dpi`.
    pub fn rung(dpi: u32, quality: u8) -> Settings {
        Settings {
            image_dpi: Some(dpi),
            jpeg_quality: quality,
            strip_metadata: true,
            remove_unused: true,
            recompress_streams: true,
        }
    }
}

/// The size the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub enum Target {
    #[serde(rename = "percent")]
    Percent(u8),
    #[serde(rename = "maxBytes")]
    MaxBytes(u64),
}

impl Target {
    pub fn validate(&self) -> Result<(), CompressError> {
        match *self {
            Target::Percent(p) if !(1..=95).contains(&p) => Err(CompressError::InvalidTarget(
                "Percent must be between 1 and 95.".into(),
            )),
            Target::MaxBytes(0) => Err(CompressError::InvalidTarget(
                "Maximum size must be at least 1 byte.".into(),
            )),
            _ => Ok(()),
        }
    }

    /// The byte budget for a source of `bytes_before` (floor for percent).
    pub fn bytes(&self, bytes_before: u64) -> u64 {
        match *self {
            Target::Percent(p) => {
                let keep = 100u128.saturating_sub(u128::from(p));
                (u128::from(bytes_before) * keep / 100) as u64
            }
            Target::MaxBytes(n) => n,
        }
    }
}

/// Resource caps (R17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_input_bytes: usize,
    pub max_stream_bytes: usize,
    pub max_image_pixels: u64,
    pub cache_bytes: usize,
    /// Estimated peak bytes of image work in flight across the pool (decoded pixels,
    /// the resampler's float intermediate and the output). A single image above this
    /// runs alone.
    pub inflight_bytes: u64,
    pub max_form_depth: u32,
    /// Parsed content operations retained at once while walking placements.
    pub max_retained_ops: usize,
    pub threads: usize,
}

impl Default for Limits {
    fn default() -> Self {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Limits {
            max_input_bytes: 1 << 30,
            max_stream_bytes: 256 << 20,
            max_image_pixels: 100_000_000,
            cache_bytes: 512 << 20,
            inflight_bytes: 1 << 30,
            max_form_depth: 16,
            max_retained_ops: 4_000_000,
            threads: cpus.min(4),
        }
    }
}

/// Why an image was left as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkipReason {
    Jpeg2000,
    Jbig2,
    Ccitt,
    OtherFilter,
    Cmyk,
    Indexed,
    OtherColorSpace,
    BitDepth,
    Masked,
    Inline,
    Unplaced,
    TooLarge,
    Damaged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkipCount {
    pub reason: SkipReason,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageReport {
    pub total: u32,
    pub recompressed: u32,
    pub kept: u32,
    pub skipped: Vec<SkipCount>,
}

impl ImageReport {
    /// Images that could not be recompressed (sum of all skip counts).
    pub fn unsupported(&self) -> u32 {
        self.skipped.iter().map(|s| s.count).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Metadata,
    UnusedObjects,
    Streams,
    Images,
    ObjectStreams,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepSaving {
    pub step: Step,
    pub bytes_saved: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub steps: Vec<StepSaving>,
    pub images: ImageReport,
    pub settings: Settings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedDoc {
    pub bytes: Vec<u8>,
    pub report: Report,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOutcome {
    pub doc: CompressedDoc,
    pub target: u64,
    pub target_met: bool,
}

/// Progress callback payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(
    tag = "stage",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Progress {
    Lossless,
    Rasterize {
        page: u32,
    },
    Rung {
        index: u8,
        dpi: u32,
        quality: u8,
        images_done: u32,
        images_total: u32,
    },
    Refine {
        dpi: u32,
        quality: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompressError {
    #[error("This protected PDF can't be compressed.")]
    Protected,
    #[error("invalid PDF: {0}")]
    InvalidPdf(String),
    #[error("The file is too large to compress.")]
    TooLarge,
    #[error("{0}")]
    InvalidTarget(String),
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Io(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn percent_target_floors() {
        assert_eq!(Target::Percent(50).bytes(1001), 500);
        assert_eq!(Target::Percent(1).bytes(100), 99);
    }

    #[test]
    fn max_bytes_target_ignores_before() {
        assert_eq!(Target::MaxBytes(5 * MB).bytes(1), 5_242_880);
    }

    #[test]
    fn target_validation() {
        assert!(Target::Percent(0).validate().is_err());
        assert!(Target::Percent(96).validate().is_err());
        assert!(Target::Percent(95).validate().is_ok());
        assert!(Target::MaxBytes(0).validate().is_err());
    }

    #[test]
    fn target_json_shape() {
        let t: Target =
            serde_json::from_value(json!({"kind":"maxBytes","value":10485760})).unwrap();
        assert_eq!(t, Target::MaxBytes(10 * MB));
        let p: Target = serde_json::from_value(json!({"kind":"percent","value":50})).unwrap();
        assert_eq!(p, Target::Percent(50));
    }

    #[test]
    fn ladder_is_gentle_to_aggressive() {
        assert!(LADDER
            .windows(2)
            .all(|w| w[0].0 > w[1].0 && w[0].1 > w[1].1));
    }

    #[test]
    fn percent_does_not_overflow() {
        assert_eq!(Target::Percent(50).bytes(u64::MAX), u64::MAX / 2);
    }

    #[test]
    fn unsupported_sums_skips() {
        let r = ImageReport {
            total: 5,
            recompressed: 1,
            kept: 1,
            skipped: vec![
                SkipCount {
                    reason: SkipReason::Cmyk,
                    count: 2,
                },
                SkipCount {
                    reason: SkipReason::Inline,
                    count: 1,
                },
            ],
        };
        assert_eq!(r.unsupported(), 3);
    }
}
