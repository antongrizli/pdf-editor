//! The personal signature library: the model, image normalisation, and a directory-backed
//! store (`signatures.json` index plus one `<id>.png` per signature).
//!
//! Signatures are user data and never leave the machine; nothing here logs image bytes.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};

pub const MAX_INPUT_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_MEGAPIXELS: u64 = 40;
pub const MAX_WIDTH_PX: u32 = 1200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SignatureKind {
    Drawn,
    Typed,
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub id: String,
    pub name: String,
    pub kind: SignatureKind,
    pub png: Vec<u8>,
    pub width_px: u32,
    pub height_px: u32,
}

/// Signatures that loaded, plus one human-readable warning per entry that was skipped.
#[derive(Debug, Default, Serialize)]
pub struct Loaded {
    pub signatures: Vec<Signature>,
    pub warnings: Vec<String>,
}

/// Decodes PNG or JPEG (CMYK and Adobe JPEGs included), shrinks anything wider than
/// [`MAX_WIDTH_PX`] keeping its aspect, and re-encodes as PNG with an alpha channel.
///
/// Refuses input over 25 MB or over 40 megapixels; the pixel limit is checked from the header
/// before any pixel is decoded. EXIF orientation is applied and not carried into the PNG.
pub fn normalize_image(bytes: &[u8]) -> CoreResult<Vec<u8>> {
    use image::{ImageDecoder, ImageFormat, ImageReader};
    use std::io::Cursor;

    let bad = |what: &str, e: image::ImageError| CoreError::InvalidRequest(format!("{what}: {e}"));
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(CoreError::InvalidRequest(
            "the image is larger than 25 MB".into(),
        ));
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| CoreError::InvalidRequest(format!("the image could not be read: {e}")))?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png) | Some(ImageFormat::Jpeg)
    ) {
        return Err(CoreError::InvalidRequest(
            "the image is not a PNG or JPEG file".into(),
        ));
    }
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| bad("the image could not be read", e))?;
    if u64::from(w) * u64::from(h) > MAX_MEGAPIXELS * 1_000_000 {
        return Err(CoreError::InvalidRequest(
            "the image is larger than 40 megapixels".into(),
        ));
    }
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| CoreError::InvalidRequest(format!("the image could not be read: {e}")))?
        .into_decoder()
        .map_err(|e| bad("the image could not be decoded", e))?;
    // Phone photos carry an EXIF orientation; apply it so the PNG (which has none) is upright.
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| bad("the image could not be decoded", e))?;
    decoded.apply_orientation(orientation);
    let mut rgba = decoded.to_rgba8();
    if rgba.width() > MAX_WIDTH_PX {
        let new_h = (u64::from(rgba.height()) * u64::from(MAX_WIDTH_PX) / u64::from(rgba.width()))
            .max(1) as u32;
        rgba = image::imageops::resize(
            &rgba,
            MAX_WIDTH_PX,
            new_h,
            image::imageops::FilterType::Lanczos3,
        );
    }
    let mut out = Vec::new();
    rgba.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|e| CoreError::InvalidRequest(format!("the image could not be encoded: {e}")))?;
    Ok(out)
}

// ---- storage ----

const INDEX: &str = "signatures.json";
const MAX_NAME_CHARS: usize = 100;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    name: String,
    kind: SignatureKind,
    width_px: u32,
    height_px: u32,
}

fn io_err(path: &Path, e: std::io::Error) -> CoreError {
    CoreError::Io(format!("{}: {e}", path.display()))
}

/// Ids are lowercase hex we generate; anything else could escape the directory.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn new_id() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut h = RandomState::new().build_hasher();
    h.write_u64(nanos);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!(
        "{nanos:x}{:04x}{:08x}",
        COUNTER.load(Ordering::Relaxed) & 0xffff,
        h.finish() as u32
    )
}

/// Writes next to `path` then renames over it, so a reader never sees a partial file.
fn write_atomic(path: &Path, bytes: &[u8]) -> CoreResult<()> {
    use std::io::Write;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".{}.tmp", new_id()));
    let tmp = path.with_file_name(tmp_name);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp).map_err(|e| io_err(&tmp, e))?;
        f.write_all(bytes).map_err(|e| io_err(&tmp, e))?;
        f.sync_all().map_err(|e| io_err(&tmp, e))?;
        std::fs::rename(&tmp, path).map_err(|e| io_err(path, e))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Width and height from a PNG's IHDR, or `None` when the bytes are not a PNG.
fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || png[..8] != *b"\x89PNG\r\n\x1a\n" || png[12..16] != *b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(png[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

fn png_path(dir: &Path, id: &str) -> std::path::PathBuf {
    dir.join(format!("{id}.png"))
}

enum IndexError {
    /// The file could not be read (permissions, a directory in the way, ...): leave it alone.
    Unreadable(String),
    /// The file was read but is not a JSON list: safe to set aside and start afresh.
    Damaged(String),
}

impl IndexError {
    fn message(self) -> String {
        match self {
            IndexError::Unreadable(m) | IndexError::Damaged(m) => m,
        }
    }
}

/// An index entry: one we understand, or the raw JSON of one we do not (damaged, bad id, or
/// written by a newer app version). Skipped entries are written back untouched.
enum Item {
    Good(Entry),
    Skipped(serde_json::Value),
}

/// Reads the index entries one by one; a bad entry becomes a warning, never an error.
fn read_index(dir: &Path) -> Result<(Vec<Item>, Vec<String>), IndexError> {
    let path = dir.join(INDEX);
    let raw = match std::fs::read(&path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], vec![])),
        Err(e) => {
            return Err(IndexError::Unreadable(format!(
                "could not read {INDEX}: {e}"
            )))
        }
    };
    let items: Vec<serde_json::Value> = serde_json::from_slice(&raw)
        .map_err(|e| IndexError::Damaged(format!("{INDEX} is damaged: {e}")))?;
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    for (n, item) in items.into_iter().enumerate() {
        match serde_json::from_value::<Entry>(item.clone()) {
            Ok(e) if valid_id(&e.id) => entries.push(Item::Good(e)),
            Ok(_) => {
                warnings.push(format!("signature entry {n} has an invalid id; skipped"));
                entries.push(Item::Skipped(item));
            }
            Err(e) => {
                warnings.push(format!("signature entry {n} is damaged ({e}); skipped"));
                entries.push(Item::Skipped(item));
            }
        }
    }
    Ok((entries, warnings))
}

#[cfg(test)]
thread_local! {
    /// Makes the next `write_index` fail after the PNG is already on disk.
    static FAIL_INDEX_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn write_index(dir: &Path, entries: &[Item]) -> CoreResult<()> {
    #[cfg(test)]
    if FAIL_INDEX_WRITE.with(|f| f.replace(false)) {
        return Err(CoreError::Io("injected index write failure".into()));
    }
    let values: Vec<serde_json::Value> = entries
        .iter()
        .map(|i| match i {
            Item::Good(e) => serde_json::to_value(e).unwrap_or(serde_json::Value::Null),
            Item::Skipped(v) => v.clone(),
        })
        .collect();
    let json = serde_json::to_vec_pretty(&values)
        .map_err(|e| CoreError::Io(format!("could not write {INDEX}: {e}")))?;
    write_atomic(&dir.join(INDEX), &json)
}

/// Loads every readable signature. A missing directory is an empty library.
pub fn load(dir: &Path) -> Loaded {
    let (entries, mut warnings) = match read_index(dir) {
        Ok(v) => v,
        Err(e) => {
            return Loaded {
                signatures: vec![],
                warnings: vec![e.message()],
            }
        }
    };
    let mut signatures = Vec::new();
    for e in entries.into_iter().filter_map(|i| match i {
        Item::Good(e) => Some(e),
        Item::Skipped(_) => None,
    }) {
        let png = match std::fs::read(png_path(dir, &e.id)) {
            Ok(p) => p,
            Err(err) => {
                warnings.push(format!(
                    "signature {} could not be read ({err}); skipped",
                    e.id
                ));
                continue;
            }
        };
        match png_dimensions(&png) {
            Some((width_px, height_px)) => signatures.push(Signature {
                id: e.id,
                name: e.name,
                kind: e.kind,
                png,
                width_px,
                height_px,
            }),
            None => warnings.push(format!("signature {} is not a valid PNG; skipped", e.id)),
        }
    }
    Loaded {
        signatures,
        warnings,
    }
}

fn clean_name(name: &str) -> CoreResult<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidRequest("the name is empty".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(CoreError::InvalidRequest(format!(
            "the name is longer than {MAX_NAME_CHARS} characters"
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(CoreError::InvalidRequest(
            "the name contains control characters".into(),
        ));
    }
    Ok(name.to_owned())
}

/// Normalises the image and stores it. The PNG is written first, then the index; if the index
/// write fails the PNG is removed again, so a failure leaves the library as it was.
pub fn save(dir: &Path, name: &str, kind: SignatureKind, bytes: &[u8]) -> CoreResult<Signature> {
    let name = clean_name(name)?;
    let png = normalize_image(bytes)?;
    let (width_px, height_px) = png_dimensions(&png)
        .ok_or_else(|| CoreError::InvalidRequest("the image could not be encoded".into()))?;
    std::fs::create_dir_all(dir).map_err(|e| io_err(dir, e))?;
    let mut entries = match read_index(dir) {
        Ok((entries, _)) => entries,
        Err(IndexError::Unreadable(m)) => return Err(CoreError::Io(m)),
        Err(IndexError::Damaged(_)) => {
            // Keep the damaged index for the user instead of overwriting it.
            let index = dir.join(INDEX);
            let kept = dir.join(format!("signatures.corrupt-{}.json", new_id()));
            std::fs::rename(&index, &kept).map_err(|e| io_err(&index, e))?;
            vec![]
        }
    };
    let id = new_id();
    write_atomic(&png_path(dir, &id), &png)?;
    entries.push(Item::Good(Entry {
        id: id.clone(),
        name: name.clone(),
        kind,
        width_px,
        height_px,
    }));
    if let Err(e) = write_index(dir, &entries) {
        let _ = std::fs::remove_file(png_path(dir, &id));
        return Err(e);
    }
    Ok(Signature {
        id,
        name,
        kind,
        png,
        width_px,
        height_px,
    })
}

/// Removes a signature. An id that is not in the library is not an error.
pub fn delete(dir: &Path, id: &str) -> CoreResult<()> {
    if !valid_id(id) {
        return Err(CoreError::InvalidRequest("not a signature id".into()));
    }
    let (mut entries, _) = read_index(dir).map_err(|e| {
        CoreError::Io(format!(
            "the signature library is unavailable: {}",
            e.message()
        ))
    })?;
    let before = entries.len();
    entries.retain(|i| !matches!(i, Item::Good(e) if e.id == id));
    if entries.len() != before {
        write_index(dir, &entries)?;
    }
    match std::fs::remove_file(png_path(dir, id)) {
        Ok(()) => Ok(()),
        // The library no longer lists it; a leftover file is an orphan, not a failure.
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("signature library: could not remove {id}.png: {e}");
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    const CMYK_JPEG: &[u8] = include_bytes!("../tests/fixtures/cmyk-red-16px.jpg");

    fn png_of(w: u32, h: u32, px: Rgba<u8>) -> Vec<u8> {
        let img = RgbaImage::from_pixel(w, h, px);
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn decode(png: &[u8]) -> RgbaImage {
        image::load_from_memory_with_format(png, ImageFormat::Png)
            .unwrap()
            .to_rgba8()
    }

    fn invalid(r: CoreResult<impl std::fmt::Debug>) -> String {
        match r {
            Err(CoreError::InvalidRequest(m)) => m,
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    #[test]
    fn normalize_keeps_alpha() {
        let out = normalize_image(&png_of(10, 6, Rgba([10, 20, 30, 77]))).unwrap();
        let img = decode(&out);
        assert_eq!(img.dimensions(), (10, 6));
        assert_eq!(img.get_pixel(3, 3).0, [10, 20, 30, 77]);
    }

    #[test]
    fn normalize_reads_cmyk_jpeg() {
        let out = normalize_image(CMYK_JPEG).unwrap();
        let img = decode(&out);
        assert_eq!(img.dimensions(), (16, 16));
        let p = img.get_pixel(8, 8).0;
        assert!(
            p[0] > 120 && p[1] < 100 && p[2] < 100 && p[3] == 255,
            "got {p:?}"
        );
    }

    #[test]
    fn normalize_downscales_wide_images_keeping_aspect() {
        let out = normalize_image(&png_of(6000, 1500, Rgba([0, 0, 0, 255]))).unwrap();
        assert_eq!(decode(&out).dimensions(), (1200, 300));
    }

    #[test]
    fn normalize_never_upscales() {
        let out = normalize_image(&png_of(300, 100, Rgba([0, 0, 0, 255]))).unwrap();
        assert_eq!(decode(&out).dimensions(), (300, 100));
    }

    #[test]
    fn normalize_refuses_corrupt_and_empty_input() {
        invalid(normalize_image(b"definitely not an image"));
        invalid(normalize_image(&[]));
        let mut png = png_of(8, 8, Rgba([1, 2, 3, 255]));
        png.truncate(png.len() / 2);
        invalid(normalize_image(&png));
    }

    #[test]
    fn normalize_refuses_oversized_input() {
        let big = vec![0u8; MAX_INPUT_BYTES + 1];
        assert!(invalid(normalize_image(&big)).contains("25 MB"));
    }

    #[test]
    fn normalize_refuses_too_many_pixels_from_header_alone() {
        // A valid IHDR claiming 8000x8000 (64 MP) with no pixel data: refused before decoding.
        let mut png = png_of(1, 1, Rgba([0, 0, 0, 255]));
        png[16..20].copy_from_slice(&8000u32.to_be_bytes());
        png[20..24].copy_from_slice(&8000u32.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        assert!(invalid(normalize_image(&png)).contains("megapixels"));
    }

    fn sample(dir: &Path, name: &str, kind: SignatureKind) -> Signature {
        save(dir, name, kind, &png_of(20, 10, Rgba([0, 0, 0, 255]))).unwrap()
    }

    #[test]
    fn round_trips_through_index_and_png_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("signatures");
        let a = sample(&dir, "Work", SignatureKind::Drawn);
        let b = sample(&dir, "Ana Pérez", SignatureKind::Typed);
        assert_ne!(a.id, b.id);
        assert_eq!((a.width_px, a.height_px), (20, 10));
        assert!(dir.join("signatures.json").is_file());
        assert!(dir.join(format!("{}.png", a.id)).is_file());

        let loaded = load(&dir);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.signatures, vec![a, b]);
    }

    #[test]
    fn missing_directory_loads_empty_without_warning() {
        let tmp = tempfile::tempdir().unwrap();
        let loaded = load(&tmp.path().join("nope"));
        assert!(loaded.signatures.is_empty() && loaded.warnings.is_empty());
    }

    #[test]
    fn corrupt_entries_are_skipped_and_the_rest_load() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let good = sample(dir, "Good", SignatureKind::Image);
        let gone = sample(dir, "Gone", SignatureKind::Image);
        let broken_png = sample(dir, "Broken", SignatureKind::Image);
        std::fs::remove_file(dir.join(format!("{}.png", gone.id))).unwrap();
        std::fs::write(dir.join(format!("{}.png", broken_png.id)), b"junk").unwrap();
        // Splice in an entry of the wrong shape and one with a path-traversal id.
        let mut index: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("signatures.json")).unwrap()).unwrap();
        let list = index.as_array_mut().unwrap();
        list.push(serde_json::json!({"nonsense": true}));
        list.push(serde_json::json!({"id": "../evil", "name": "x", "kind": "drawn", "widthPx": 1, "heightPx": 1}));
        std::fs::write(dir.join("signatures.json"), index.to_string()).unwrap();

        let loaded = load(dir);
        assert_eq!(loaded.signatures, vec![good]);
        assert_eq!(loaded.warnings.len(), 4, "{:?}", loaded.warnings);
    }

    #[test]
    fn unparsable_index_loads_empty_with_a_warning_and_is_kept_on_next_save() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("signatures.json"), b"{ not json").unwrap();
        let loaded = load(dir);
        assert!(loaded.signatures.is_empty());
        assert_eq!(loaded.warnings.len(), 1);

        let s = sample(dir, "New", SignatureKind::Drawn);
        assert_eq!(load(dir).signatures, vec![s]);
        let backups: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read(backups[0].path()).unwrap(), b"{ not json");
    }

    #[test]
    fn failed_save_leaves_no_partial_files_and_keeps_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let keep = sample(dir, "Keep", SignatureKind::Drawn);
        // A directory on the index path makes the index unreadable: save must fail up front,
        // before writing anything (the post-PNG rollback has its own test below).
        let index = dir.join("signatures.json");
        let saved = std::fs::read(&index).unwrap();
        std::fs::remove_file(&index).unwrap();
        std::fs::create_dir(&index).unwrap();

        let err = save(
            dir,
            "Doomed",
            SignatureKind::Drawn,
            &png_of(5, 5, Rgba([0, 0, 0, 255])),
        );
        assert!(matches!(err, Err(CoreError::Io(_))), "{err:?}");
        let names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.contains("tmp")), "{names:?}");
        assert_eq!(
            names.iter().filter(|n| n.ends_with(".png")).count(),
            1,
            "{names:?}"
        );

        std::fs::remove_dir(&index).unwrap();
        std::fs::write(&index, saved).unwrap();
        assert_eq!(load(dir).signatures, vec![keep]);
    }

    #[test]
    fn save_validates_name_and_image() {
        let tmp = tempfile::tempdir().unwrap();
        let ok = png_of(4, 4, Rgba([0, 0, 0, 255]));
        invalid(save(tmp.path(), "   ", SignatureKind::Drawn, &ok));
        invalid(save(
            tmp.path(),
            &"x".repeat(101),
            SignatureKind::Drawn,
            &ok,
        ));
        invalid(save(tmp.path(), "bad\nname", SignatureKind::Drawn, &ok));
        invalid(save(tmp.path(), "fine", SignatureKind::Image, b"nope"));
        assert!(load(tmp.path()).signatures.is_empty());
        let s = save(tmp.path(), "  Trim me  ", SignatureKind::Typed, &ok).unwrap();
        assert_eq!(s.name, "Trim me");
    }

    #[test]
    fn delete_removes_entry_and_file_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let a = sample(dir, "A", SignatureKind::Drawn);
        let b = sample(dir, "B", SignatureKind::Drawn);
        delete(dir, &a.id).unwrap();
        assert!(!dir.join(format!("{}.png", a.id)).exists());
        assert_eq!(load(dir).signatures, vec![b]);
        delete(dir, &a.id).unwrap();
        invalid(delete(dir, "../../etc/passwd"));
    }

    #[test]
    fn ids_are_unique() {
        let tmp = tempfile::tempdir().unwrap();
        let ids: std::collections::HashSet<_> = (0..50)
            .map(|_| sample(tmp.path(), "n", SignatureKind::Drawn).id)
            .collect();
        assert_eq!(ids.len(), 50);
    }

    fn jpeg_with_orientation(orientation: u16) -> Vec<u8> {
        // Left half red, right half blue, 40x20.
        let mut img = image::RgbImage::new(40, 20);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = if x < 20 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            };
        }
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&img)
            .unwrap();
        let mut tiff = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
        tiff.extend_from_slice(&orientation.to_be_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let mut seg = vec![0xFF, 0xE1];
        seg.extend_from_slice(&((tiff.len() + 2) as u16).to_be_bytes());
        seg.extend_from_slice(&tiff);
        jpeg.splice(2..2, seg);
        jpeg
    }

    #[test]
    fn normalize_applies_exif_orientation() {
        // Orientation 6 = rotate 90 clockwise: 40x20 becomes 20x40, red half on top.
        let out = decode(&normalize_image(&jpeg_with_orientation(6)).unwrap());
        assert_eq!(out.dimensions(), (20, 40));
        let top = out.get_pixel(10, 5).0;
        let bottom = out.get_pixel(10, 35).0;
        assert!(top[0] > 200 && top[2] < 60, "top {top:?}");
        assert!(bottom[2] > 200 && bottom[0] < 60, "bottom {bottom:?}");
        // Orientation 1 leaves it alone.
        let plain = decode(&normalize_image(&jpeg_with_orientation(1)).unwrap());
        assert_eq!(plain.dimensions(), (40, 20));
    }

    fn index_values(dir: &Path) -> Vec<serde_json::Value> {
        serde_json::from_slice(&std::fs::read(dir.join(INDEX)).unwrap()).unwrap()
    }

    fn splice_bad_entries(dir: &Path) -> Vec<serde_json::Value> {
        let mut list = index_values(dir);
        list.push(serde_json::json!({"id": "abc", "name": "Future", "kind": "hologram", "widthPx": 1, "heightPx": 1, "extra": [1]}));
        list.push(serde_json::json!({"nonsense": true}));
        std::fs::write(dir.join(INDEX), serde_json::to_vec(&list).unwrap()).unwrap();
        list[list.len() - 2..].to_vec()
    }

    #[test]
    fn save_and_delete_keep_entries_that_were_skipped_on_load() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let a = sample(dir, "A", SignatureKind::Drawn);
        let bad = splice_bad_entries(dir);
        let b = sample(dir, "B", SignatureKind::Drawn);
        let after_save = index_values(dir);
        assert!(bad.iter().all(|v| after_save.contains(v)), "{after_save:?}");
        delete(dir, &a.id).unwrap();
        let after_delete = index_values(dir);
        assert!(
            bad.iter().all(|v| after_delete.contains(v)),
            "{after_delete:?}"
        );
        assert_eq!(load(dir).signatures, vec![b]);
    }

    #[test]
    fn index_write_failure_after_the_png_is_written_rolls_back_fully() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let keep = sample(dir, "Keep", SignatureKind::Drawn);
        let index_before = std::fs::read(dir.join(INDEX)).unwrap();
        FAIL_INDEX_WRITE.with(|f| f.set(true));
        let err = save(
            dir,
            "Doomed",
            SignatureKind::Drawn,
            &png_of(5, 5, Rgba([0, 0, 0, 255])),
        );
        assert!(matches!(err, Err(CoreError::Io(_))), "{err:?}");
        let names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.contains("tmp")), "{names:?}");
        assert_eq!(
            names.iter().filter(|n| n.ends_with(".png")).count(),
            1,
            "{names:?}"
        );
        assert_eq!(std::fs::read(dir.join(INDEX)).unwrap(), index_before);
        assert_eq!(load(dir).signatures, vec![keep]);
    }

    #[test]
    fn delete_succeeds_when_the_png_cannot_be_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let a = sample(dir, "A", SignatureKind::Drawn);
        // A non-empty directory in place of the file makes remove_file fail (not NotFound).
        let png = dir.join(format!("{}.png", a.id));
        std::fs::remove_file(&png).unwrap();
        std::fs::create_dir(&png).unwrap();
        std::fs::write(png.join("x"), b"x").unwrap();
        delete(dir, &a.id).unwrap();
        assert!(index_values(dir).is_empty());
    }
}
