//! `pdftile://` URL parsing, bounded LRU cache, stale generation cancellation,
//! and off-worker fast PNG / 24-bit BGR BMP encoding.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use pdf_core::{CoreError, DocId, DocWorker, TileRequest};

/// Default capacity of the encoded tile/thumbnail LRU cache (64 MiB).
pub const DEFAULT_TILE_CACHE_BYTES: usize = 64 << 20;
const MAX_SINGLE_CACHE_ENTRY_BYTES: usize = 8 << 20;
const MAX_TRACKED_GEN_DOCS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TileFormat {
    Png,
    Bmp,
}

impl TileFormat {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Bmp => "image/bmp",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum TileRoute {
    Tile(TileRequest),
    Thumb { doc: DocId, page: u32, max_px: u32 },
}

impl TileRoute {
    fn doc_id(&self) -> DocId {
        match *self {
            Self::Tile(req) => req.doc,
            Self::Thumb { doc, .. } => doc,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ParsedTileRequest {
    pub route: TileRoute,
    pub format: TileFormat,
    pub rev: Option<u64>,
    pub gen: Option<u64>,
    pub prio: u8,
}

fn num<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad number: {s:?}"))
}

fn parse_path_with_format(path: &str) -> Result<(TileRoute, TileFormat), String> {
    let (stem, format) = if let Some(s) = path.strip_suffix(".png") {
        (s, TileFormat::Png)
    } else if let Some(s) = path.strip_suffix(".bmp") {
        (s, TileFormat::Bmp)
    } else {
        return Err("path must end in .png or .bmp".into());
    };
    let stem = stem.strip_prefix('/').ok_or("path must start with /")?;
    let parts: Vec<&str> = stem.split('/').collect();
    let route = match parts.as_slice() {
        ["tile", doc, page, scale_milli, x, y, w, h] => TileRoute::Tile(TileRequest {
            doc: DocId(num(doc)?),
            page: num(page)?,
            scale: num::<u32>(scale_milli)? as f32 / 1000.0,
            x: num(x)?,
            y: num(y)?,
            w: num(w)?,
            h: num(h)?,
        }),
        ["thumb", doc, page, max_px] => TileRoute::Thumb {
            doc: DocId(num(doc)?),
            page: num(page)?,
            max_px: num(max_px)?,
        },
        _ => return Err(format!("unrecognized path: {path:?}")),
    };
    Ok((route, format))
}

/// Parses a URL path such as `/tile/1/0/2000/0/0/512/512.png` (or `.bmp`)
/// (`scaleMilli` = round(scale * 1000)) or `/thumb/1/0/160.png`.
#[allow(dead_code)]
pub fn parse_tile_path(path: &str) -> Result<TileRoute, String> {
    parse_path_with_format(path).map(|(route, _)| route)
}

/// Parses path and optional query parameters (`r=<u64>`, `gen=<u64>`,
/// `prio=visible|thumb|prefetch|background`).
pub fn parse_tile_request(path: &str, query: Option<&str>) -> Result<ParsedTileRequest, String> {
    let (route, format) = parse_path_with_format(path)?;
    let mut rev = None;
    let mut gen = None;
    let mut prio = match route {
        TileRoute::Tile(_) => DocWorker::PRIORITY_VISIBLE,
        TileRoute::Thumb { .. } => DocWorker::PRIORITY_THUMBNAIL,
    };

    if let Some(q) = query {
        for pair in q.split('&').filter(|s| !s.is_empty()) {
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            match k {
                "r" => rev = Some(num::<u64>(v)?),
                "gen" => gen = Some(num::<u64>(v)?),
                "prio" => {
                    prio = match v {
                        "visible" => DocWorker::PRIORITY_VISIBLE,
                        "thumb" => DocWorker::PRIORITY_THUMBNAIL,
                        "prefetch" => DocWorker::PRIORITY_PREFETCH,
                        "background" => DocWorker::PRIORITY_BACKGROUND,
                        _ => return Err(format!("bad priority: {v:?}")),
                    };
                }
                _ => {}
            }
        }
    }

    Ok(ParsedTileRequest {
        route,
        format,
        rev,
        gen,
        prio,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TileCacheKey {
    Tile {
        doc: u64,
        page: u32,
        rev: u64,
        format: TileFormat,
        scale_bits: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
    },
    Thumb {
        doc: u64,
        page: u32,
        rev: u64,
        format: TileFormat,
        max_px: u32,
    },
}

impl TileCacheKey {
    fn from_parsed(req: &ParsedTileRequest) -> Option<Self> {
        let rev = req.rev?;
        Some(match req.route {
            TileRoute::Tile(t) => Self::Tile {
                doc: t.doc.0,
                page: t.page,
                rev,
                format: req.format,
                scale_bits: t.scale.to_bits(),
                x: t.x,
                y: t.y,
                w: t.w,
                h: t.h,
            },
            TileRoute::Thumb { doc, page, max_px } => Self::Thumb {
                doc: doc.0,
                page,
                rev,
                format: req.format,
                max_px,
            },
        })
    }

    fn doc_id(&self) -> u64 {
        match *self {
            Self::Tile { doc, .. } | Self::Thumb { doc, .. } => doc,
        }
    }
}

struct TileCacheInner {
    max_bytes: usize,
    total_bytes: usize,
    next_seq: u64,
    map: HashMap<TileCacheKey, (u64, Vec<u8>)>,
    lru: BTreeMap<u64, TileCacheKey>,
}

/// Thread-safe bounded LRU cache for encoded tiles and thumbnails.
#[derive(Clone)]
pub struct TileCache {
    inner: Arc<Mutex<TileCacheInner>>,
}

impl Default for TileCache {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_TILE_CACHE_BYTES)
    }
}

impl TileCache {
    pub fn with_capacity(max_bytes: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(TileCacheInner {
                max_bytes,
                total_bytes: 0,
                next_seq: 0,
                map: HashMap::new(),
                lru: BTreeMap::new(),
            })),
        }
    }

    fn get(&self, key: &TileCacheKey) -> Option<Vec<u8>> {
        let mut inner = self.inner.lock().expect("tile cache mutex");
        let (old_seq, bytes) = {
            let (seq, data) = inner.map.get(key)?;
            (*seq, data.clone())
        };
        inner.lru.remove(&old_seq);
        inner.next_seq += 1;
        let new_seq = inner.next_seq;
        if let Some((seq, _)) = inner.map.get_mut(key) {
            *seq = new_seq;
        }
        inner.lru.insert(new_seq, *key);
        Some(bytes)
    }

    fn insert(&self, key: TileCacheKey, bytes: Vec<u8>) {
        let size = bytes.len();
        let mut inner = self.inner.lock().expect("tile cache mutex");
        if size > inner.max_bytes || size > MAX_SINGLE_CACHE_ENTRY_BYTES {
            return;
        }
        if let Some((old_seq, old_bytes)) = inner.map.remove(&key) {
            inner.lru.remove(&old_seq);
            inner.total_bytes = inner.total_bytes.saturating_sub(old_bytes.len());
        }
        while inner.total_bytes + size > inner.max_bytes {
            let Some((&oldest_seq, &oldest_key)) = inner.lru.iter().next() else {
                break;
            };
            inner.lru.remove(&oldest_seq);
            if let Some((_, removed)) = inner.map.remove(&oldest_key) {
                inner.total_bytes = inner.total_bytes.saturating_sub(removed.len());
            }
        }
        inner.next_seq += 1;
        let seq = inner.next_seq;
        inner.total_bytes += size;
        inner.map.insert(key, (seq, bytes));
        inner.lru.insert(seq, key);
    }

    pub fn evict_doc(&self, doc_id: u64) {
        let mut inner = self.inner.lock().expect("tile cache mutex");
        let keys: Vec<TileCacheKey> = inner
            .map
            .keys()
            .copied()
            .filter(|k| k.doc_id() == doc_id)
            .collect();
        for key in keys {
            if let Some((seq, removed)) = inner.map.remove(&key) {
                inner.lru.remove(&seq);
                inner.total_bytes = inner.total_bytes.saturating_sub(removed.len());
            }
        }
    }

    #[cfg(test)]
    fn total_bytes(&self) -> usize {
        self.inner.lock().expect("tile cache mutex").total_bytes
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner.lock().expect("tile cache mutex").map.len()
    }
}

/// Per-document monotonic viewport generation registry for stale request cancellation.
#[derive(Clone, Default)]
pub struct TileGenRegistry {
    docs: Arc<Mutex<HashMap<u64, Arc<AtomicU64>>>>,
}

impl TileGenRegistry {
    /// Records `req_gen` if newer and returns `(shared_latest, is_already_stale)`.
    pub fn advance_and_check(&self, doc_id: u64, req_gen: u64) -> (Arc<AtomicU64>, bool) {
        let atom = {
            let mut map = self.docs.lock().expect("tile gen mutex");
            if !map.contains_key(&doc_id) && map.len() >= MAX_TRACKED_GEN_DOCS {
                if let Some(&victim) = map.keys().next() {
                    map.remove(&victim);
                }
            }
            Arc::clone(
                map.entry(doc_id)
                    .or_insert_with(|| Arc::new(AtomicU64::new(0))),
            )
        };
        let prev = atom.fetch_max(req_gen, Ordering::AcqRel);
        (atom, req_gen < prev)
    }

    pub fn evict_doc(&self, doc_id: u64) {
        self.docs.lock().expect("tile gen mutex").remove(&doc_id);
    }
}

pub fn encode_png_fast(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    let mut png = Vec::with_capacity((width as usize * height as usize).min(65536) + 256);
    // `Up` turns blank paper into runs of zeros, which the fast compressor shrinks.
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Up)
        .write_image(rgb, width, height, ExtendedColorType::Rgb8)
        .map_err(|e| format!("png encode failed: {e}"))?;
    Ok(png)
}

/// Encodes an uncompressed 24-bit bottom-up BGR BMP (`image/bmp`).
pub fn encode_bmp_24(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w
        .checked_mul(3)
        .ok_or_else(|| "bmp width overflow".to_string())?;
    if rgb.len() != row_bytes.saturating_mul(h) {
        return Err("rgb buffer size mismatch".into());
    }
    let padded_row = (row_bytes + 3) & !3;
    let pixel_bytes = padded_row
        .checked_mul(h)
        .ok_or_else(|| "bmp pixel size overflow".to_string())?;
    let file_size = 54usize
        .checked_add(pixel_bytes)
        .ok_or_else(|| "bmp file size overflow".to_string())?;
    let file_size_u32 =
        u32::try_from(file_size).map_err(|_| "bmp exceeds 4 GiB limit".to_string())?;
    let pixel_bytes_u32 =
        u32::try_from(pixel_bytes).map_err(|_| "bmp pixel data exceeds 4 GiB limit".to_string())?;
    let width_i32 = i32::try_from(width).map_err(|_| "bmp width exceeds i32".to_string())?;
    let height_i32 = i32::try_from(height).map_err(|_| "bmp height exceeds i32".to_string())?;

    let mut out = Vec::with_capacity(file_size);
    // BITMAPFILEHEADER (14 bytes)
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_size_u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    // BITMAPINFOHEADER (40 bytes)
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&width_i32.to_le_bytes());
    out.extend_from_slice(&height_i32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&pixel_bytes_u32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    let pad = padded_row - row_bytes;
    for y in (0..h).rev() {
        let row = &rgb[y * row_bytes..(y + 1) * row_bytes];
        for px in row.as_chunks::<3>().0 {
            out.push(px[2]);
            out.push(px[1]);
            out.push(px[0]);
        }
        out.resize(out.len() + pad, 0);
    }
    Ok(out)
}

fn status_for(e: &CoreError) -> u16 {
    match e {
        CoreError::UnknownDoc(_) | CoreError::PageOutOfRange { .. } => 404,
        CoreError::InvalidRequest(_) => 400,
        CoreError::Cancelled => 499,
        _ => 500,
    }
}

/// Serves one `pdftile://` request with optional `?r=&gen=&prio=`, Rust LRU caching,
/// stale generation cancellation, and off-worker encoding.
/// Returns `(status, content_type, body)`.
pub fn handle_request(
    worker: &DocWorker,
    cache: &TileCache,
    gen_reg: &TileGenRegistry,
    path: &str,
    query: Option<&str>,
) -> (u16, &'static str, Vec<u8>) {
    let parsed = match parse_tile_request(path, query) {
        Ok(r) => r,
        Err(msg) => return (400, "text/plain", msg.into_bytes()),
    };

    let doc_id = parsed.route.doc_id();
    let gen_token = if let Some(req_gen) = parsed.gen {
        let (atom, stale) = gen_reg.advance_and_check(doc_id.0, req_gen);
        if stale {
            return (499, "text/plain", b"cancelled".to_vec());
        }
        Some((atom, req_gen))
    } else {
        None
    };

    let cache_key = TileCacheKey::from_parsed(&parsed);
    if let Some(ref key) = cache_key {
        if let Some(cached) = cache.get(key) {
            return (200, parsed.format.mime(), cached);
        }
    }

    let raw_res = match parsed.route {
        TileRoute::Tile(req) => {
            worker.render_tile_raw_with_priority(req, parsed.prio, gen_token.clone())
        }
        TileRoute::Thumb { doc, page, max_px } => worker.render_thumbnail_raw_with_priority(
            doc,
            page,
            max_px,
            parsed.prio,
            gen_token.clone(),
        ),
    };

    let raw = match raw_res {
        Ok(raw) => raw,
        Err(CoreError::UnknownDoc(id)) => {
            cache.evict_doc(id);
            gen_reg.evict_doc(id);
            return (
                404,
                "text/plain",
                CoreError::UnknownDoc(id).to_string().into_bytes(),
            );
        }
        Err(CoreError::Cancelled) => {
            return (499, "text/plain", b"cancelled".to_vec());
        }
        Err(e) => {
            return (status_for(&e), "text/plain", e.to_string().into_bytes());
        }
    };

    finish_render(cache, cache_key, parsed.format, raw, gen_token)
}

/// Encodes and caches a render, then answers 499 if the viewport has moved on: the pixels are
/// still right, and the same tile asked for again costs nothing.
fn finish_render(
    cache: &TileCache,
    cache_key: Option<TileCacheKey>,
    format: TileFormat,
    raw: pdf_core::RawImage,
    gen_token: Option<(Arc<AtomicU64>, u64)>,
) -> (u16, &'static str, Vec<u8>) {
    let encoded = match format {
        TileFormat::Png => encode_png_fast(raw.width, raw.height, &raw.rgb),
        TileFormat::Bmp => encode_bmp_24(raw.width, raw.height, &raw.rgb),
    };
    let body = match encoded {
        Ok(bytes) => bytes,
        Err(msg) => return (500, "text/plain", msg.into_bytes()),
    };
    if let Some(key) = cache_key {
        cache.insert(key, body.clone());
    }
    if gen_token.is_some_and(|(atom, req_gen)| req_gen < atom.load(Ordering::Acquire)) {
        return (499, "text/plain", b"cancelled".to_vec());
    }
    (200, format.mime(), body)
}

/// Builds the HTTP response with `Cache-Control: private, max-age=3600, immutable` on 200 OK
/// and `Cache-Control: no-store` on non-200 responses.
pub fn build_response(
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
) -> tauri::http::Response<Vec<u8>> {
    let cache_control = if status == 200 {
        "private, max-age=3600, immutable"
    } else {
        "no-store"
    };
    tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", content_type)
        .header("Cache-Control", cache_control)
        .body(body)
        .expect("valid response")
}

/// Serves one request: `(status, body)`. Body is PNG/BMP on 200, else a message.
/// Blocks on the worker; call from a blocking context.
#[allow(dead_code)]
pub fn handle_tile_request(worker: &DocWorker, path: &str) -> (u16, Vec<u8>) {
    let cache = TileCache::with_capacity(0);
    let gen_reg = TileGenRegistry::default();
    let (status, _, body) = handle_request(worker, &cache, &gen_reg, path, None);
    (status, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_render_that_went_stale_is_still_cached() {
        let cache = TileCache::default();
        let parsed = parse_tile_request("/tile/1/0/1000/0/0/2/2.png", Some("r=3&gen=4")).unwrap();
        let key = TileCacheKey::from_parsed(&parsed).unwrap();
        let raw = pdf_core::RawImage {
            width: 2,
            height: 2,
            rgb: vec![255; 12],
        };
        let newer = Arc::new(AtomicU64::new(5));
        let (status, _, _) = finish_render(&cache, Some(key), parsed.format, raw, Some((newer, 4)));
        assert_eq!(status, 499);
        assert!(cache.get(&key).is_some());
    }

    #[test]
    fn a_blank_tile_encodes_small() {
        let white = vec![255u8; 512 * 512 * 3];
        let png = encode_png_fast(512, 512, &white).unwrap();
        assert!(png.len() < 20_000, "{} bytes", png.len());
    }

    #[test]
    fn parses_tile() {
        let TileRoute::Tile(t) = parse_tile_path("/tile/7/2/1500/512/0/512/256.png").unwrap()
        else {
            panic!()
        };
        assert_eq!(
            (t.doc, t.page, t.scale, t.x, t.y, t.w, t.h),
            (DocId(7), 2, 1.5, 512, 0, 512, 256)
        );
    }

    #[test]
    fn parses_thumb() {
        assert!(matches!(
            parse_tile_path("/thumb/7/0/160.png").unwrap(),
            TileRoute::Thumb {
                doc: DocId(7),
                page: 0,
                max_px: 160
            }
        ));
    }

    #[test]
    fn parses_bmp_and_query_params() {
        let parsed = parse_tile_request(
            "/tile/3/1/2000/0/0/256/256.bmp",
            Some("r=9&gen=42&prio=prefetch"),
        )
        .unwrap();
        assert_eq!(parsed.format, TileFormat::Bmp);
        assert_eq!(parsed.rev, Some(9));
        assert_eq!(parsed.gen, Some(42));
        assert_eq!(parsed.prio, DocWorker::PRIORITY_PREFETCH);

        let thumb = parse_tile_request("/thumb/3/0/160.png", Some("r=4")).unwrap();
        assert_eq!(thumb.format, TileFormat::Png);
        assert_eq!(thumb.rev, Some(4));
        assert_eq!(thumb.gen, None);
        assert_eq!(thumb.prio, DocWorker::PRIORITY_THUMBNAIL);
    }

    #[test]
    fn rejects_malformed() {
        for p in [
            "/tile/7/2/1500/512/0/512.png",
            "/tile/x/2/1/0/0/1/1.png",
            "/other/1.png",
            "/tile/7/2/1500/512/0/512/256",
            "/tile/7/2/1500/512/0/512/256.jpg",
            "",
        ] {
            assert!(parse_tile_path(p).is_err(), "{p}");
        }
        assert!(parse_tile_request("/tile/7/0/1000/0/0/64/64.png", Some("r=bad")).is_err());
        assert!(parse_tile_request("/tile/7/0/1000/0/0/64/64.png", Some("gen=bad")).is_err());
        assert!(parse_tile_request("/tile/7/0/1000/0/0/64/64.png", Some("prio=nope")).is_err());
    }

    fn worker() -> DocWorker {
        crate::test_worker()
    }

    #[test]
    fn handler_status_codes() {
        let w = worker();
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/pdf-core/tests/fixtures/three_pages.pdf");
        let info = w.open(fixture, None).unwrap();
        let id = info.id.0;

        let (s, body) = handle_tile_request(&w, &format!("/tile/{id}/0/1000/0/0/64/64.png"));
        assert_eq!(s, 200);
        assert_eq!(&body[1..4], b"PNG");
        let (s, _) = handle_tile_request(&w, &format!("/thumb/{id}/1/80.png"));
        assert_eq!(s, 200);
        let (s, _) = handle_tile_request(&w, "/tile/999/0/1000/0/0/64/64.png");
        assert_eq!(s, 404);
        let (s, _) = handle_tile_request(&w, &format!("/tile/{id}/99/1000/0/0/64/64.png"));
        assert_eq!(s, 404);
        let (s, _) = handle_tile_request(&w, "/tile/bogus.png");
        assert_eq!(s, 400);
        let (s, _) = handle_tile_request(&w, &format!("/tile/{id}/0/1000/0/0/0/0.png"));
        assert_eq!(s, 400);
    }

    #[test]
    fn cache_hits_lru_eviction_and_headers() {
        let w = worker();
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/pdf-core/tests/fixtures/three_pages.pdf");
        let info = w.open(fixture, None).unwrap();
        let id = info.id.0;

        let cache = TileCache::default();
        let gen_reg = TileGenRegistry::default();

        // Request without `r=` does NOT populate cache.
        let (s, ct, _) = handle_request(
            &w,
            &cache,
            &gen_reg,
            &format!("/tile/{id}/0/1000/0/0/64/64.png"),
            None,
        );
        assert_eq!((s, ct), (200, "image/png"));
        assert_eq!(cache.len(), 0);

        // Request with `r=0` populates cache and hits on repeat.
        let (s, ct, png1) = handle_request(
            &w,
            &cache,
            &gen_reg,
            &format!("/tile/{id}/0/1000/0/0/64/64.png"),
            Some("r=0"),
        );
        assert_eq!((s, ct), (200, "image/png"));
        assert_eq!(cache.len(), 1);
        let (_, _, png2) = handle_request(
            &w,
            &cache,
            &gen_reg,
            &format!("/tile/{id}/0/1000/0/0/64/64.png"),
            Some("r=0"),
        );
        assert_eq!(png1, png2);
        assert!(image::load_from_memory(&png1).is_ok());

        // BMP route returns valid 24-bit BGR BMP header & dimensions.
        let (s, ct, bmp) = handle_request(
            &w,
            &cache,
            &gen_reg,
            &format!("/tile/{id}/0/1000/0/0/65/64.bmp"),
            Some("r=0"),
        );
        assert_eq!((s, ct), (200, "image/bmp"));
        assert_eq!(&bmp[0..2], b"BM");
        // Row stride for 65px * 3 = 195 -> padded to 196 bytes; 64 rows -> 54 + 196*64 = 12598.
        assert_eq!(bmp.len(), 54 + 196 * 64);

        // Stale gen cancels with 499, same/newer gen succeeds.
        let (s, _, _) = handle_request(
            &w,
            &cache,
            &gen_reg,
            &format!("/tile/{id}/0/1000/0/0/64/64.png"),
            Some("r=0&gen=10"),
        );
        assert_eq!(s, 200);
        let (s, _, _) = handle_request(
            &w,
            &cache,
            &gen_reg,
            &format!("/tile/{id}/0/1000/0/0/64/64.png"),
            Some("r=0&gen=9"),
        );
        assert_eq!(s, 499);

        // Headers check.
        let ok_resp = build_response(200, "image/png", png1);
        assert_eq!(
            ok_resp.headers().get("Cache-Control").unwrap(),
            "private, max-age=3600, immutable"
        );
        let err_resp = build_response(499, "text/plain", b"cancelled".to_vec());
        assert_eq!(err_resp.headers().get("Cache-Control").unwrap(), "no-store");

        // Close doc and verify UnknownDoc evicts doc entries from cache and gen_reg.
        w.close(info.id).unwrap();
        let (s, _, _) = handle_request(
            &w,
            &cache,
            &gen_reg,
            &format!("/tile/{id}/1/1000/0/0/64/64.png"),
            Some("r=0&gen=11"),
        );
        assert_eq!(s, 404);
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.total_bytes(), 0);
    }

    #[test]
    fn tile_cache_respects_byte_budget_lru() {
        let cache = TileCache::with_capacity(200);
        let k1 = TileCacheKey::Thumb {
            doc: 1,
            page: 0,
            rev: 0,
            format: TileFormat::Png,
            max_px: 80,
        };
        let k2 = TileCacheKey::Thumb {
            doc: 1,
            page: 1,
            rev: 0,
            format: TileFormat::Png,
            max_px: 80,
        };
        let k3 = TileCacheKey::Thumb {
            doc: 1,
            page: 2,
            rev: 0,
            format: TileFormat::Png,
            max_px: 80,
        };
        cache.insert(k1, vec![1; 100]);
        cache.insert(k2, vec![2; 100]);
        // Touch k1 so k2 becomes least-recently-used.
        assert!(cache.get(&k1).is_some());
        cache.insert(k3, vec![3; 100]);
        assert!(cache.get(&k1).is_some());
        assert!(cache.get(&k2).is_none());
        assert!(cache.get(&k3).is_some());
        assert_eq!(cache.total_bytes(), 200);
    }

    #[test]
    #[ignore]
    fn bench_tile_protocol_cold_vs_lru_cache_hit() {
        let w = worker();
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/pdf-core/tests/fixtures/three_pages.pdf");
        let info = w.open(fixture, None).unwrap();
        let id = info.id.0;
        let cache = TileCache::default();
        let gen_reg = TileGenRegistry::default();

        let paths: Vec<String> = (0..4)
            .flat_map(|row| {
                (0..4).map(move |col| {
                    format!("/tile/{id}/0/2000/{}/{}/306/396.png", col * 306, row * 396)
                })
            })
            .collect();

        let t0 = std::time::Instant::now();
        for p in &paths {
            let (s, _, b) = handle_request(&w, &cache, &gen_reg, p, Some("r=0"));
            assert_eq!(s, 200);
            assert!(!b.is_empty());
        }
        let cold_png = t0.elapsed();

        let t1 = std::time::Instant::now();
        for p in &paths {
            let (s, _, b) = handle_request(&w, &cache, &gen_reg, p, Some("r=0"));
            assert_eq!(s, 200);
            assert!(!b.is_empty());
        }
        let hit_png = t1.elapsed();

        let bmp_paths: Vec<String> = paths.iter().map(|p| p.replace(".png", ".bmp")).collect();
        let t2 = std::time::Instant::now();
        for p in &bmp_paths {
            let (s, _, b) = handle_request(&w, &cache, &gen_reg, p, Some("r=0"));
            assert_eq!(s, 200);
            assert!(!b.is_empty());
        }
        let cold_bmp = t2.elapsed();

        println!(
            "[POST-M2 TILE_PROTOCOL 16x] cold_fast_png={:?} lru_hit_png={:?} cold_bmp={:?}",
            cold_png, hit_png, cold_bmp
        );
        w.close(info.id).unwrap();
    }
}
