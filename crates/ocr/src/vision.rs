use std::cell::RefCell;
use std::sync::OnceLock;

use image::RgbImage;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, AnyThread};
use objc2_core_foundation::{CFData, CFRetained};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
    CGImageAlphaInfo,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSIndexSet, NSObjectProtocol, NSOperatingSystemVersion,
    NSProcessInfo, NSRange, NSString,
};
use objc2_vision::{
    VNComputeStageMain, VNImageRequestHandler, VNRecognizeTextRequest,
    VNRecognizeTextRequestRevision3, VNRecognizedText, VNRectangleObservation, VNRequest,
    VNRequestTextRecognitionLevel,
};

use crate::adapter::{build_line, normalized_quad, validate_image_size};
use crate::{
    probe_vision_availability, unavailable_error, OcrAvailability, OcrEngine, OcrError, OcrLine,
    OcrOptions, OcrQuad, OcrRecognitionLevel, VisionEngine,
};

static PLATFORM_AVAILABILITY: OnceLock<OcrAvailability> = OnceLock::new();
static SUPPORTED_LANGUAGES: OnceLock<Vec<String>> = OnceLock::new();

/// Remembers an answer that cannot change while the app runs: Vision works, or the system is
/// too old. A failed query may be passing trouble, so it is asked again next time.
fn settled(
    cell: &OnceLock<OcrAvailability>,
    probe: impl FnOnce() -> OcrAvailability,
) -> OcrAvailability {
    if let Some(known) = cell.get() {
        return known.clone();
    }
    let answer = probe();
    if answer.available || answer.reason.as_deref() == Some("unsupported_os") {
        let _ = cell.set(answer.clone());
    }
    answer
}

pub(crate) fn probe_platform_vision_availability() -> OcrAvailability {
    settled(&PLATFORM_AVAILABILITY, query_platform_vision)
}

fn query_platform_vision() -> OcrAvailability {
    autoreleasepool(|_| {
        let process_info = NSProcessInfo::processInfo();
        let os_ok = process_info.isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
            majorVersion: 14,
            minorVersion: 0,
            patchVersion: 0,
        });
        if !os_ok {
            let ver = process_info.operatingSystemVersion();
            return OcrAvailability {
                available: false,
                platform_supported: true,
                os_supported: false,
                compute_supported: false,
                reason: Some("unsupported_os".into()),
                detail: Some(format!(
                    "macOS 14.0 or newer is required for Apple Vision OCR (found {}.{}.{}).",
                    ver.majorVersion, ver.minorVersion, ver.patchVersion
                )),
            };
        }

        let Some(cls) = AnyClass::get(c"VNRecognizeTextRequest") else {
            return OcrAvailability {
                available: false,
                platform_supported: true,
                os_supported: false,
                compute_supported: false,
                reason: Some("unsupported_os".into()),
                detail: Some(
                    "Apple Vision VNRecognizeTextRequest class is unavailable on this OS.".into(),
                ),
            };
        };

        let revisions: Retained<NSIndexSet> = unsafe { msg_send![cls, supportedRevisions] };
        if !revisions.containsIndex(VNRecognizeTextRequestRevision3) {
            return OcrAvailability {
                available: false,
                platform_supported: true,
                os_supported: false,
                compute_supported: false,
                reason: Some("unsupported_os".into()),
                detail: Some(
                    "Apple Vision text recognition revision 3 is not supported on this OS.".into(),
                ),
            };
        }

        let request = VNRecognizeTextRequest::new();
        unsafe { request.setRevision(VNRecognizeTextRequestRevision3) };

        if request.respondsToSelector(objc2::sel!(supportedComputeStageDevicesAndReturnError:)) {
            let devices: Result<
                Retained<NSDictionary<NSString, NSArray<AnyObject>>>,
                Retained<NSError>,
            > = unsafe { msg_send![&*request, supportedComputeStageDevicesAndReturnError: _] };
            match devices {
                Ok(dict) => {
                    let has_main = unsafe { VNComputeStageMain }
                        .and_then(|stage| dict.objectForKey(stage))
                        .is_some_and(|arr| arr.count() > 0);
                    if !has_main {
                        return OcrAvailability {
                                    available: false,
                                    platform_supported: true,
                                    os_supported: true,
                                    compute_supported: false,
                                    reason: Some("unsupported_compute".into()),
                                    detail: Some(
                                        "No Apple Vision compute devices are available for VNComputeStageMain."
                                            .into(),
                                    ),
                                };
                    }
                }
                Err(err) => {
                    return OcrAvailability {
                        available: false,
                        platform_supported: true,
                        os_supported: true,
                        compute_supported: false,
                        reason: Some("unsupported_compute".into()),
                        detail: Some(format!(
                            "Apple Vision compute device query failed: {}",
                            err.localizedDescription()
                        )),
                    };
                }
            }
        }

        match supported_languages_uncached(&request) {
            Ok(langs) if !langs.is_empty() => OcrAvailability {
                available: true,
                platform_supported: true,
                os_supported: true,
                compute_supported: true,
                reason: None,
                detail: None,
            },
            Ok(_) => OcrAvailability {
                available: false,
                platform_supported: true,
                os_supported: true,
                compute_supported: false,
                reason: Some("unsupported_compute".into()),
                detail: Some("Apple Vision reported no supported recognition languages.".into()),
            },
            Err(err) => OcrAvailability {
                available: false,
                platform_supported: true,
                os_supported: true,
                compute_supported: false,
                reason: Some("unsupported_compute".into()),
                detail: Some(err.to_string()),
            },
        }
    })
}

fn ensure_available() -> Result<(), OcrError> {
    let avail = probe_vision_availability();
    if avail.available {
        Ok(())
    } else {
        Err(unavailable_error(avail))
    }
}

fn cached_supported_languages() -> Result<Vec<String>, OcrError> {
    ensure_available()?;
    if let Some(langs) = SUPPORTED_LANGUAGES.get() {
        return Ok(langs.clone());
    }
    let langs = autoreleasepool(|_| {
        let req = VNRecognizeTextRequest::new();
        unsafe { req.setRevision(VNRecognizeTextRequestRevision3) };
        supported_languages_uncached(&req)
    })?;
    let _ = SUPPORTED_LANGUAGES.set(langs.clone());
    Ok(langs)
}

fn filter_languages(languages: &[String]) -> Result<Vec<String>, OcrError> {
    if languages.is_empty() {
        return Ok(Vec::new());
    }
    let supported = cached_supported_languages()?;
    let chosen: Vec<String> = languages
        .iter()
        .filter(|language| supported.contains(language))
        .cloned()
        .collect();
    if chosen.is_empty() {
        return Err(OcrError::NoSupportedLanguages);
    }
    Ok(chosen)
}

fn perform_request(
    request: &VNRecognizeTextRequest,
    image: &RgbImage,
) -> Result<Vec<OcrLine>, OcrError> {
    let cg_image = rgb_to_cgimage(image)?;
    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            &cg_image,
            &NSDictionary::new(),
        )
    };
    let requests = NSArray::<VNRequest>::from_slice(&[request]);
    handler
        .performRequests_error(&requests)
        .map_err(vision_error)?;

    let Some(observations) = request.results() else {
        return Ok(Vec::new());
    };
    Ok((0..observations.count())
        .filter_map(|index| {
            let observation = observations.objectAtIndex(index);
            let candidates = observation.topCandidates(1);
            let candidate = candidates.firstObject()?;
            let confidence = candidate.confidence();
            let quad = rectangle_quad(&observation)?;
            let string = candidate.string();
            let text = string.to_string();
            let utf16_len = string.length();
            Some(build_line(text, confidence, quad, |range| {
                if range.is_empty() || range.end > utf16_len {
                    return None;
                }
                word_box(&candidate, NSRange::new(range.start, range.len()))
            }))
        })
        .collect())
}

impl OcrEngine for VisionEngine {
    fn supported_languages(&self) -> Result<Vec<String>, OcrError> {
        cached_supported_languages()
    }

    fn availability(&self) -> OcrAvailability {
        probe_vision_availability()
    }

    fn recognize(&self, image: &RgbImage, languages: &[String]) -> Result<Vec<OcrLine>, OcrError> {
        self.recognize_with_options(image, languages, &OcrOptions::default())
    }

    fn recognize_with_options(
        &self,
        image: &RgbImage,
        languages: &[String],
        options: &OcrOptions,
    ) -> Result<Vec<OcrLine>, OcrError> {
        ensure_available()?;
        validate_image_size(image.width(), image.height())?;
        let filtered_languages = filter_languages(languages)?;
        autoreleasepool(|_| {
            let request = new_base_request();
            configure_request(&request, options, &filtered_languages);
            perform_request(&request, image)
        })
    }
}

/// Single-threaded warm Vision session used inside the dedicated worker loop to reuse
/// `VNRecognizeTextRequest` across requests while resetting per-request options and languages.
pub(crate) struct VisionSession {
    request: RefCell<Option<Retained<VNRecognizeTextRequest>>>,
}

impl VisionSession {
    pub(crate) fn new() -> Self {
        Self {
            request: RefCell::new(None),
        }
    }
}

impl OcrEngine for VisionSession {
    fn supported_languages(&self) -> Result<Vec<String>, OcrError> {
        cached_supported_languages()
    }

    fn availability(&self) -> OcrAvailability {
        probe_vision_availability()
    }

    fn recognize(&self, image: &RgbImage, languages: &[String]) -> Result<Vec<OcrLine>, OcrError> {
        self.recognize_with_options(image, languages, &OcrOptions::default())
    }

    fn recognize_with_options(
        &self,
        image: &RgbImage,
        languages: &[String],
        options: &OcrOptions,
    ) -> Result<Vec<OcrLine>, OcrError> {
        ensure_available()?;
        validate_image_size(image.width(), image.height())?;
        let filtered_languages = filter_languages(languages)?;
        autoreleasepool(|_| {
            let mut slot = self.request.borrow_mut();
            let request = slot.get_or_insert_with(new_base_request);
            configure_request(request, options, &filtered_languages);
            let result = perform_request(request, image);
            if result.is_err() {
                // Drop cached request if Vision fails so a future call never reuses poisoned state.
                *slot = None;
            }
            result
        })
    }
}

fn new_base_request() -> Retained<VNRecognizeTextRequest> {
    let request = VNRecognizeTextRequest::new();
    // Revision 3 is available on the application's macOS 14 deployment target.
    unsafe { request.setRevision(VNRecognizeTextRequestRevision3) };
    // On macOS 27.2.1, `setUsesCPUOnly(false)` triggers ANECompilerService contention
    // (`CRImageReaderError error 1`) and ~60s per-binary cold-start compilation, while explicit
    // `MLGPUComputeDevice` fails on `VNRequestTextRecognitionLevel::Fast` ("unsupported compute
    // device"). CPU-only execution supports both `Accurate` and `Fast` cleanly across warm calls.
    #[allow(deprecated)]
    unsafe {
        request.setUsesCPUOnly(true);
    }
    request.setUsesLanguageCorrection(true);
    request
}

fn configure_request(request: &VNRecognizeTextRequest, options: &OcrOptions, languages: &[String]) {
    let level = match options.recognition_level {
        OcrRecognitionLevel::Accurate => VNRequestTextRecognitionLevel::Accurate,
        OcrRecognitionLevel::Fast => VNRequestTextRecognitionLevel::Fast,
    };
    request.setRecognitionLevel(level);
    if languages.is_empty() {
        // Clear any prior request's explicit language list before enabling auto-detection.
        request.setRecognitionLanguages(&NSArray::new());
        request.setAutomaticallyDetectsLanguage(true);
    } else {
        let chosen: Vec<_> = languages.iter().map(|l| NSString::from_str(l)).collect();
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&chosen));
        // Disabling automatic language detection when explicit languages are supplied
        // avoids loading the extra language-id model and cuts latency with identical parity.
        request.setAutomaticallyDetectsLanguage(false);
    }
}

fn rgb_to_cgimage(image: &RgbImage) -> Result<CFRetained<CGImage>, OcrError> {
    let width = image.width() as usize;
    let height = image.height() as usize;
    let cf_data = CFData::from_bytes(image.as_raw());
    let provider = CGDataProvider::with_cf_data(Some(&cf_data))
        .ok_or_else(|| OcrError::Vision("failed to create CGDataProvider".into()))?;
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .or_else(CGColorSpace::new_device_rgb)
        .ok_or_else(|| OcrError::Vision("failed to create RGB CGColorSpace".into()))?;
    unsafe {
        CGImage::new(
            width,
            height,
            8,
            24,
            width * 3,
            Some(&space),
            CGBitmapInfo(CGImageAlphaInfo::None.0),
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
    .ok_or_else(|| OcrError::Vision("failed to create 24-bpp RGB CGImage".into()))
}

fn supported_languages_uncached(request: &VNRecognizeTextRequest) -> Result<Vec<String>, OcrError> {
    let supported =
        unsafe { request.supportedRecognitionLanguagesAndReturnError() }.map_err(vision_error)?;
    Ok((0..supported.count())
        .map(|index| supported.objectAtIndex(index).to_string())
        .collect())
}

fn word_box(candidate: &VNRecognizedText, range: NSRange) -> Option<OcrQuad> {
    // The caller has checked the bounds against the candidate NSString. The range
    // was derived from its UTF-8 scalar boundaries, so it cannot split a surrogate pair.
    let result = unsafe { candidate.boundingBoxForRange_error(range) };
    rectangle_quad(result.ok()?.as_ref())
}

fn rectangle_quad(rectangle: &VNRectangleObservation) -> Option<OcrQuad> {
    let points = unsafe {
        [
            rectangle.topLeft(),
            rectangle.topRight(),
            rectangle.bottomLeft(),
            rectangle.bottomRight(),
        ]
    };
    normalized_quad(points.map(|point| [point.x, point.y]))
}

fn vision_error(error: Retained<NSError>) -> OcrError {
    OcrError::Vision(error.localizedDescription().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FORCE_VISION_UNAVAILABLE_ENV;

    #[test]
    fn forced_unavailable_blocks_vision_engine_and_session() {
        let _guard = crate::tests::ENV_LOCK.lock().unwrap();
        struct ResetEnv;
        impl Drop for ResetEnv {
            fn drop(&mut self) {
                std::env::remove_var(FORCE_VISION_UNAVAILABLE_ENV);
            }
        }
        let _reset = ResetEnv;

        std::env::set_var(FORCE_VISION_UNAVAILABLE_ENV, "platform");
        let img = RgbImage::new(4, 4);
        assert!(matches!(
            VisionEngine.supported_languages(),
            Err(OcrError::UnsupportedPlatform)
        ));
        assert!(matches!(
            VisionEngine.recognize(&img, &[]),
            Err(OcrError::UnsupportedPlatform)
        ));
        assert!(matches!(
            VisionSession::new().recognize(&img, &[]),
            Err(OcrError::UnsupportedPlatform)
        ));

        std::env::set_var(FORCE_VISION_UNAVAILABLE_ENV, "os");
        assert!(matches!(
            VisionEngine.recognize_with_options(&img, &[], &OcrOptions::default()),
            Err(OcrError::Vision(msg)) if msg.contains("14.0")
        ));
    }
}

#[cfg(test)]
mod availability_cache_tests {
    use super::*;

    fn unavailable(reason: &str) -> OcrAvailability {
        OcrAvailability {
            available: false,
            platform_supported: true,
            os_supported: true,
            compute_supported: false,
            reason: Some(reason.into()),
            detail: None,
        }
    }

    #[test]
    fn only_a_settled_answer_is_remembered() {
        let cell = OnceLock::new();
        assert!(!settled(&cell, || unavailable("unsupported_compute")).available);
        assert!(cell.get().is_none(), "a failed query is asked again");
        let mut working = unavailable("");
        working.available = true;
        assert!(settled(&cell, || working.clone()).available);
        assert!(settled(&cell, || unavailable("unsupported_compute")).available);

        let old_system = OnceLock::new();
        settled(&old_system, || unavailable("unsupported_os"));
        assert!(old_system.get().is_some(), "the system will not change");
    }
}
