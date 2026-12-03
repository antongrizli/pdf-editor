//! Bounded, strict decoding of eligible images. Memory is checked against `Limits`
//! before anything is allocated. Truncated or corrupt data is `Damaged`, never a
//! partial image. The caller wraps this in `catch_unwind` (Task 5).
//!
//! JPEG checks, in order: the marker structure must end with EOI (`jpeg_is_complete`);
//! for baseline Huffman frames every scan's entropy data must decode to exactly its
//! blocks, ending at the next marker (`baseline_scans_exact`: corrupt data that still
//! happens to decode, such as a zeroed run, leaves bytes over or runs short); then the
//! (lenient) decoder runs.
//!
//! Known limits: Huffman codes often resynchronise after a short corrupt run, so a
//! small mid-stream corruption can still decode to exactly the right blocks and yields
//! a picture with artifacts (pinned by `midstream_jpeg_corruption_is_tolerated`).
//! Progressive and other non-baseline JPEGs get only the EOI check, so their corrupt
//! entropy data decodes leniently (the decoder paints what it cannot read grey).

use super::classify::{get, indexed_palette, Codec, Eligible};
use crate::{Limits, SkipReason};
use image::{
    codecs::jpeg::JpegDecoder, ColorType, DynamicImage, GrayImage, ImageDecoder, RgbImage,
};
use lopdf::{Document, Object, Stream};
use std::io::{Cursor, Read};

pub(crate) fn decode(
    doc: &Document,
    stream: &Stream,
    e: &Eligible,
    limits: &Limits,
) -> Result<DynamicImage, SkipReason> {
    let pixels = u64::from(e.width) * u64::from(e.height);
    if e.width == 0 || e.height == 0 || !matches!(e.components, 1 | 3) {
        return Err(SkipReason::Damaged);
    }
    if pixels > limits.max_image_pixels {
        return Err(SkipReason::TooLarge);
    }
    let bytes = pixels * u64::from(e.components);
    if bytes > limits.max_stream_bytes as u64 {
        return Err(SkipReason::TooLarge);
    }
    if let Some(bits) = e.indexed_bits {
        return decode_indexed(doc, stream, e, bits, bytes as usize, limits);
    }
    match e.codec {
        Codec::Dct => decode_dct(&stream.content, e, bytes, limits),
        Codec::Flate => decode_flate(&stream.content, e, bytes as usize, limits),
    }
}

/// Walks the JPEG marker structure and reports whether the frame is closed by an
/// EOI marker. The decoder underneath is lenient and returns a partial picture for
/// a truncated scan, so completeness is checked here (thumbnails inside APPn
/// segments are skipped by length, so their EOI cannot be mistaken for ours).
fn jpeg_is_complete(d: &[u8]) -> bool {
    if d.len() < 4 || d[0] != 0xFF || d[1] != 0xD8 {
        return false;
    }
    let mut p = 2;
    loop {
        // Next marker: skip fill bytes.
        while d.get(p) == Some(&0xFF) && d.get(p + 1) == Some(&0xFF) {
            p += 1;
        }
        if d.get(p) != Some(&0xFF) {
            return false;
        }
        let Some(&m) = d.get(p + 1) else {
            return false;
        };
        p += 2;
        match m {
            0xD9 => return true,
            0x01 | 0xD0..=0xD7 => continue,
            0x00 | 0xD8 => return false,
            _ => {}
        }
        let Some(len) = d
            .get(p..p + 2)
            .map(|b| usize::from(b[0]) << 8 | usize::from(b[1]))
        else {
            return false;
        };
        if len < 2 || p + len > d.len() {
            return false;
        }
        p += len;
        if m == 0xDA {
            // Entropy-coded data runs to the next real marker.
            loop {
                match d.get(p) {
                    None => return false,
                    Some(0xFF) => match d.get(p + 1) {
                        None => return false,
                        Some(0x00 | 0xD0..=0xD7) => p += 2,
                        Some(_) => break,
                    },
                    Some(_) => p += 1,
                }
            }
        }
    }
}

/// Codes up to this many bits are decoded by one table lookup.
const LOOKUP_BITS: u32 = 9;

/// A JPEG Huffman table in the canonical form of ITU T.81 F.2.2.3, plus a lookup
/// table for the short codes (`(length << 8) | symbol`, 0 when longer).
struct Huffman {
    maxcode: [i32; 17],
    mincode: [i32; 17],
    valptr: [usize; 17],
    vals: Vec<u8>,
    lookup: Vec<u16>,
}

impl Huffman {
    /// Parses one table (16 counts, then the symbols) from the front of `seg`; returns
    /// it and the bytes used. `None` for a short segment or an over-full code.
    fn parse(seg: &[u8]) -> Option<(Huffman, usize)> {
        let counts = seg.get(..16)?;
        let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
        let vals = seg.get(16..16 + total)?.to_vec();
        let mut h = Huffman {
            maxcode: [-1; 17],
            mincode: [0; 17],
            valptr: [0; 17],
            vals,
            lookup: vec![0; 1 << LOOKUP_BITS],
        };
        let (mut code, mut k) = (0i32, 0usize);
        for l in 1..=16 {
            let n = i32::from(counts[l - 1]);
            if n > 0 {
                h.valptr[l] = k;
                h.mincode[l] = code;
                code += n;
                k += n as usize;
                if code > 1 << l {
                    return None;
                }
                h.maxcode[l] = code - 1;
            }
            code <<= 1;
        }
        for l in 1..=LOOKUP_BITS as usize {
            for c in h.mincode[l]..=h.maxcode[l] {
                let sym = u16::from(h.vals[h.valptr[l] + (c - h.mincode[l]) as usize]);
                let shift = LOOKUP_BITS as usize - l;
                let first = (c as usize) << shift;
                h.lookup[first..first + (1 << shift)].fill((l as u16) << 8 | sym);
            }
        }
        Some((h, 16 + total))
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Option<u8> {
        bits.fill();
        let e = self.lookup[bits.peek(LOOKUP_BITS) as usize];
        if e != 0 {
            bits.consume(u32::from(e >> 8))?;
            return Some(e as u8);
        }
        let ahead = bits.peek(16) as i32;
        for l in LOOKUP_BITS as usize + 1..=16 {
            let code = ahead >> (16 - l);
            if code <= self.maxcode[l] {
                bits.consume(l as u32)?;
                return self
                    .vals
                    .get(self.valptr[l] + (code - self.mincode[l]) as usize)
                    .copied();
            }
        }
        None
    }
}

/// Bits of entropy-coded data, most significant first. `FF 00` is a stuffed `FF`; any
/// other `FF xx` is a marker, which ends the data (it is never read into the buffer).
struct Bits<'a> {
    d: &'a [u8],
    /// Next byte to read into `acc`.
    p: usize,
    /// Buffered bits, left-aligned.
    acc: u64,
    /// How many bits of `acc` are valid.
    n: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.n <= 56 {
            let Some(&b) = self.d.get(self.p) else { return };
            if b == 0xFF {
                if self.d.get(self.p + 1) != Some(&0) {
                    return; // a marker (or the end): the data stops here
                }
                self.p += 1;
            }
            self.p += 1;
            self.acc |= u64::from(b) << (56 - self.n);
            self.n += 8;
        }
    }

    /// The next `k` (<= 16) bits, zero-padded past the end of the data.
    fn peek(&self, k: u32) -> u32 {
        (self.acc >> (64 - k)) as u32
    }

    /// Drops `k` (<= 16) bits; `None` when the data has fewer.
    fn consume(&mut self, k: u32) -> Option<()> {
        if self.n < k {
            self.fill();
            if self.n < k {
                return None;
            }
        }
        self.acc <<= k;
        self.n -= k;
        Some(())
    }

    /// Drops the padding bits of the current byte. Afterwards `n == 0` exactly when
    /// no buffered data is left; `p` is then the next unread byte, which must be a
    /// marker for the scan to be exact.
    fn align(&mut self) {
        let r = self.n % 8;
        self.acc <<= r;
        self.n -= r;
    }
}

/// One frame component: id, sampling factors.
#[derive(Clone, Copy)]
struct FrameComp {
    id: u8,
    h: usize,
    v: usize,
}

/// One block: a DC difference and up to 63 AC coefficients (magnitudes skipped).
fn walk_block(bits: &mut Bits<'_>, dc: &Huffman, ac: &Huffman) -> Option<()> {
    let s = dc.decode(bits)?;
    if s > 11 {
        return None;
    }
    bits.consume(u32::from(s))?;
    let mut k = 1usize;
    while k < 64 {
        let rs = ac.decode(bits)?;
        let (r, s) = (usize::from(rs >> 4), rs & 15);
        if s == 0 {
            if r != 15 {
                break; // end of block
            }
            k += 16;
        } else {
            k += r;
            if k > 63 || s > 10 {
                return None;
            }
            bits.consume(u32::from(s))?;
            k += 1;
        }
    }
    (k <= 64).then_some(())
}

/// Walks one baseline scan starting at `p` (just after the SOS segment). Returns the
/// position of the marker that must follow its last block.
fn walk_scan(
    d: &[u8],
    p: usize,
    frame: &(usize, usize, Vec<FrameComp>),
    sos: &[u8],
    tables: &[[Option<Huffman>; 4]; 2],
    restart: usize,
) -> Option<usize> {
    let (width, height, comps) = frame;
    let n = usize::from(*sos.first()?);
    if n == 0 || n > comps.len() || sos.len() != 1 + 2 * n + 3 || sos[1 + 2 * n..] != [0, 63, 0] {
        return None;
    }
    let hmax = comps.iter().map(|c| c.h).max()?;
    let vmax = comps.iter().map(|c| c.v).max()?;
    // (blocks per unit, DC table, AC table) per scan component.
    let mut scan = Vec::with_capacity(n);
    for i in 0..n {
        let (id, t) = (sos[1 + 2 * i], sos[2 + 2 * i]);
        let c = comps.iter().find(|c| c.id == id)?;
        let dc = tables[0].get(usize::from(t >> 4))?.as_ref()?;
        let ac = tables[1].get(usize::from(t & 15))?.as_ref()?;
        let blocks = if n == 1 { 1 } else { c.h * c.v };
        scan.push((c, blocks, dc, ac));
    }
    let units = if n == 1 {
        let c = scan[0].0;
        let w = (width * c.h).div_ceil(hmax);
        let h = (height * c.v).div_ceil(vmax);
        w.div_ceil(8) * h.div_ceil(8)
    } else {
        width.div_ceil(8 * hmax) * height.div_ceil(8 * vmax)
    };
    let mut bits = Bits { d, p, acc: 0, n: 0 };
    for u in 0..units {
        if restart > 0 && u > 0 && u % restart == 0 {
            bits.align();
            if bits.n != 0 {
                return None; // data left before the restart marker
            }
            while d.get(bits.p) == Some(&0xFF) && d.get(bits.p + 1) == Some(&0xFF) {
                bits.p += 1;
            }
            match d.get(bits.p..bits.p + 2) {
                Some([0xFF, 0xD0..=0xD7]) => bits.p += 2,
                _ => return None,
            }
        }
        for &(_, blocks, dc, ac) in &scan {
            for _ in 0..blocks {
                walk_block(&mut bits, dc, ac)?;
            }
        }
    }
    bits.align();
    if bits.n != 0 {
        return None; // data left over after the last block
    }
    // The next bytes are a marker (after optional fill).
    match d.get(bits.p..bits.p + 2) {
        Some([0xFF, m]) if *m != 0 => Some(bits.p),
        _ => None,
    }
}

/// For baseline Huffman JPEGs (SOF0, SOF1): every scan's entropy data decodes to
/// exactly the frame's blocks, with nothing left over before the next marker. Other
/// frame types pass unchecked. By design (fail closed, so the image keeps its bytes):
/// 12-bit SOF0/SOF1 frames are rejected, and so are DHT-less files that rely on default
/// tables (Motion-JPEG frames), since a scan whose table is missing is not walked. Runs after `jpeg_is_complete`. The work is bounded by
/// the data: every block takes at least two bits.
fn baseline_scans_exact(d: &[u8]) -> bool {
    let mut tables: [[Option<Huffman>; 4]; 2] = Default::default();
    let mut frame: Option<(usize, usize, Vec<FrameComp>)> = None;
    let mut restart = 0usize;
    let mut p = 2;
    loop {
        while d.get(p) == Some(&0xFF) && d.get(p + 1) == Some(&0xFF) {
            p += 1;
        }
        let (Some(0xFF), Some(&m)) = (d.get(p), d.get(p + 1)) else {
            return false;
        };
        p += 2;
        match m {
            0xD9 => return true,
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let Some(len) = d
            .get(p..p + 2)
            .map(|b| usize::from(b[0]) << 8 | usize::from(b[1]))
        else {
            return false;
        };
        let Some(seg) = d.get(p + 2..p + len.max(2)) else {
            return false;
        };
        p += len.max(2);
        match m {
            0xC4 => {
                let mut rest = seg;
                while let Some(&tc_th) = rest.first() {
                    let (class, id) = (usize::from(tc_th >> 4), usize::from(tc_th & 15));
                    let Some((h, used)) = Huffman::parse(&rest[1..]) else {
                        return false;
                    };
                    let Some(slot) = tables.get_mut(class).and_then(|t| t.get_mut(id)) else {
                        return false;
                    };
                    *slot = Some(h);
                    rest = &rest[1 + used..];
                }
            }
            0xC0 | 0xC1 => {
                let Some(&[8, h0, h1, w0, w1, n]) = seg.get(..6) else {
                    return false;
                };
                let (height, width) = (
                    usize::from(h0) << 8 | usize::from(h1),
                    usize::from(w0) << 8 | usize::from(w1),
                );
                let Some(spec) = seg.get(6..6 + 3 * usize::from(n)) else {
                    return false;
                };
                let comps: Vec<FrameComp> = spec
                    .chunks(3)
                    .map(|c| FrameComp {
                        id: c[0],
                        h: usize::from(c[1] >> 4),
                        v: usize::from(c[1] & 15),
                    })
                    .collect();
                let sampling_ok = comps
                    .iter()
                    .all(|c| (1..=4).contains(&c.h) && (1..=4).contains(&c.v));
                if height == 0 || width == 0 || comps.is_empty() || !sampling_ok {
                    return false;
                }
                frame = Some((width, height, comps));
            }
            // Progressive, lossless, hierarchical and arithmetic frames: not checked here.
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return true,
            0xDD => {
                let Some(&[r0, r1]) = seg.get(..2) else {
                    return false;
                };
                restart = usize::from(r0) << 8 | usize::from(r1);
            }
            0xDA => {
                let Some(f) = &frame else { return false };
                match walk_scan(d, p, f, seg, &tables, restart) {
                    Some(next) => p = next,
                    None => return false,
                }
            }
            _ => {}
        }
    }
}

fn decode_dct(
    data: &[u8],
    e: &Eligible,
    bytes: u64,
    limits: &Limits,
) -> Result<DynamicImage, SkipReason> {
    if !jpeg_is_complete(data) || !baseline_scans_exact(data) {
        return Err(SkipReason::Damaged);
    }
    let mut decoder = JpegDecoder::new(Cursor::new(data)).map_err(|_| SkipReason::Damaged)?;
    // Header first: nothing is allocated until the geometry agrees with the dictionary.
    let (w, h) = decoder.dimensions();
    if (w, h) != (e.width, e.height) {
        return Err(SkipReason::Damaged);
    }
    if u64::from(w) * u64::from(h) > limits.max_image_pixels {
        return Err(SkipReason::TooLarge);
    }
    let channels = match decoder.color_type() {
        ColorType::L8 => 1,
        ColorType::Rgb8 => 3,
        _ => return Err(SkipReason::Damaged),
    };
    if channels != e.components || decoder.total_bytes() != bytes {
        return Err(SkipReason::Damaged);
    }
    let mut cap = image::Limits::default();
    cap.max_image_width = Some(e.width);
    cap.max_image_height = Some(e.height);
    cap.max_alloc = Some(bytes.saturating_mul(2).max(1 << 20));
    decoder.set_limits(cap).map_err(|_| SkipReason::TooLarge)?;
    let img = DynamicImage::from_decoder(decoder).map_err(|_| SkipReason::Damaged)?;
    if (img.width(), img.height()) != (e.width, e.height) {
        return Err(SkipReason::Damaged);
    }
    Ok(img)
}

/// Reads exactly `need` bytes of the zlib stream, then checks that the rest of the
/// stream is well formed to its end (Adler-32 included) within `limit` decoded bytes
/// in all; extra samples are ignored. By design (fail closed), a producer that writes
/// a missing or wrong Adler-32 or no final block gets `Damaged` and keeps its bytes. A short, corrupt or unterminated stream is an
/// error: decoding only the first `need` bytes would accept a stream whose tail (or
/// checksum) shows that those bytes are wrong. The buffer grows with the data
/// actually produced, so a tiny stream that declares a huge image never allocates
/// the declared size.
fn inflate_exact(data: &[u8], need: usize, limit: usize) -> Option<Vec<u8>> {
    let mut z = flate2::read::ZlibDecoder::new(data);
    let mut out = Vec::new();
    (&mut z).take(need as u64).read_to_end(&mut out).ok()?;
    if out.len() != need {
        return None;
    }
    let extra = limit.saturating_sub(need) as u64;
    let drained = std::io::copy(&mut (&mut z).take(extra + 1), &mut std::io::sink()).ok()?;
    (drained <= extra).then_some(out)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (ia, ib, ic) = (i16::from(a), i16::from(b), i16::from(c));
    let p = ia + ib - ic;
    let (pa, pb, pc) = ((p - ia).abs(), (p - ib).abs(), (p - ic).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Undoes PNG row predictors, reading `raw` (tag byte plus `stride` bytes per row)
/// and producing a fresh buffer of `rows * stride` bytes.
fn unpredict(raw: &[u8], stride: usize, rows: usize, bpp: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; stride.checked_mul(rows)?];
    for r in 0..rows {
        let line = raw.get(r * (stride + 1)..(r + 1) * (stride + 1))?;
        let (tag, src) = (line[0], &line[1..]);
        let (done, rest) = out.split_at_mut(r * stride);
        let prev = if r == 0 {
            None
        } else {
            Some(&done[(r - 1) * stride..])
        };
        let cur = &mut rest[..stride];
        for i in 0..stride {
            let a = if i >= bpp { cur[i - bpp] } else { 0 };
            let b = prev.map_or(0, |p| p[i]);
            let c = if i >= bpp {
                prev.map_or(0, |p| p[i - bpp])
            } else {
                0
            };
            cur[i] = match tag {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(b),
                3 => src[i].wrapping_add(((u16::from(a) + u16::from(b)) / 2) as u8),
                4 => src[i].wrapping_add(paeth(a, b, c)),
                _ => return None,
            };
        }
    }
    Some(out)
}

fn decode_indexed(
    doc: &Document,
    stream: &Stream,
    e: &Eligible,
    bits: u8,
    bytes: usize,
    limits: &Limits,
) -> Result<DynamicImage, SkipReason> {
    let (components, entries, lookup) =
        indexed_palette(doc, &stream.dict)?.ok_or(SkipReason::Indexed)?;
    let comps = usize::from(components);
    let size = entries * comps;
    let decoded;
    let palette = match lookup {
        Object::String(data, _) => data.as_slice(),
        Object::Stream(s)
            if [b"DecodeParms".as_slice(), b"DP", b"F"]
                .iter()
                .all(|key| s.dict.get(key).is_err()) =>
        {
            match get(doc, &s.dict, b"Filter") {
                Some(Object::Name(name)) if name == b"FlateDecode" => {
                    decoded = inflate_exact(&s.content, size, size).ok_or(SkipReason::Damaged)?;
                    &decoded
                }
                None if s.dict.get(b"Filter").is_err() => &s.content,
                _ => return Err(SkipReason::Indexed),
            }
        }
        _ => return Err(SkipReason::Indexed),
    };
    let palette = palette.get(..size).ok_or(SkipReason::Damaged)?;
    let stride = (e.width as usize * usize::from(bits)).div_ceil(8);
    let rows = e.height as usize;
    let packed_bytes = stride * rows;
    let packed = if e.png_predictor {
        let raw = inflate_exact(
            &stream.content,
            packed_bytes + rows,
            limits.max_stream_bytes,
        )
        .ok_or(SkipReason::Damaged)?;
        unpredict(&raw, stride, rows, 1).ok_or(SkipReason::Damaged)?
    } else {
        inflate_exact(&stream.content, packed_bytes, limits.max_stream_bytes)
            .ok_or(SkipReason::Damaged)?
    };
    let mut samples = Vec::with_capacity(bytes);
    let bits = usize::from(bits);
    let mask = (1usize << bits) - 1;
    for row in packed.chunks_exact(stride) {
        for x in 0..e.width as usize {
            let offset = x * bits;
            let index = (usize::from(row[offset / 8]) >> (8 - bits - offset % 8)) & mask;
            let entry = index * comps;
            samples.extend_from_slice(
                palette
                    .get(entry..entry + comps)
                    .ok_or(SkipReason::Damaged)?,
            );
        }
    }
    image_from_samples(e, samples)
}

fn decode_flate(
    data: &[u8],
    e: &Eligible,
    bytes: usize,
    limits: &Limits,
) -> Result<DynamicImage, SkipReason> {
    let comps = usize::from(e.components);
    let stride = e.width as usize * comps;
    let rows = e.height as usize;
    let samples = if e.png_predictor {
        // `bytes` already fits the stream cap; the tag bytes add one per row.
        let need = bytes.checked_add(rows).ok_or(SkipReason::TooLarge)?;
        let raw = inflate_exact(data, need, limits.max_stream_bytes).ok_or(SkipReason::Damaged)?;
        unpredict(&raw, stride, rows, comps).ok_or(SkipReason::Damaged)?
    } else {
        inflate_exact(data, bytes, limits.max_stream_bytes).ok_or(SkipReason::Damaged)?
    };
    image_from_samples(e, samples)
}

fn image_from_samples(e: &Eligible, samples: Vec<u8>) -> Result<DynamicImage, SkipReason> {
    let img = if e.components == 1 {
        GrayImage::from_raw(e.width, e.height, samples).map(DynamicImage::ImageLuma8)
    } else {
        RgbImage::from_raw(e.width, e.height, samples).map(DynamicImage::ImageRgb8)
    };
    img.ok_or(SkipReason::Damaged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::jpeg::JpegEncoder, ExtendedColorType, GenericImageView};

    fn jpeg(w: u32, h: u32, gray: bool) -> Vec<u8> {
        let comps = if gray { 1 } else { 3 };
        let mut s = 0x9E37_79B9_u32;
        let px: Vec<u8> = (0..w * h * comps)
            .map(|i| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                ((i % 200) as u8).wrapping_add((s % 40) as u8)
            })
            .collect();
        let ct = if gray {
            ExtendedColorType::L8
        } else {
            ExtendedColorType::Rgb8
        };
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, 90)
            .encode(&px, w, h, ct)
            .unwrap();
        out
    }

    fn with_marker_before_eoi(mut j: Vec<u8>, insert: &[u8]) -> Vec<u8> {
        assert_eq!(j[j.len() - 2..], [0xFF, 0xD9]);
        let at = j.len() - 2;
        j.splice(at..at, insert.iter().copied());
        j
    }

    #[test]
    fn valid_baseline_scans_are_exact() {
        for gray in [true, false] {
            for (w, h) in [(64, 48), (17, 9), (1, 1), (300, 7)] {
                assert!(
                    baseline_scans_exact(&jpeg(w, h, gray)),
                    "{w}x{h} gray {gray}"
                );
            }
        }
    }

    #[test]
    fn zeroed_entropy_data_is_not_exact() {
        // Zero bytes decode as valid short codes, so the decoder (even in strict mode)
        // accepts this; the block count does not.
        let mut j = jpeg(200, 150, false);
        let n = j.len();
        j[n / 4..n * 3 / 4].fill(0);
        assert!(jpeg_is_complete(&j));
        assert!(!baseline_scans_exact(&j));
    }

    #[test]
    fn leftover_or_missing_entropy_data_is_not_exact() {
        let j = jpeg(64, 48, true);
        assert!(!baseline_scans_exact(&with_marker_before_eoi(
            j.clone(),
            &[0x12; 40]
        )));
        // Bytes cut from the middle of the scan: the blocks run into the EOI marker.
        let mut short = j.clone();
        let n = short.len();
        short.drain(n - 60..n - 2);
        assert!(jpeg_is_complete(&short));
        assert!(!baseline_scans_exact(&short));
    }

    /// A hand-made 16 x 8 gray baseline JPEG: one-code Huffman tables (DC 0, EOB), so
    /// every block is the two bits `00`. With `restart`, DRI 1 and an RST0 between the
    /// two MCUs; `interval` overrides the DRI value.
    fn two_block_jpeg(restart: bool, interval: u8) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00];
        j.extend([1u8; 64]);
        j.extend([0xFF, 0xC0, 0x00, 0x0B, 8, 0, 8, 0, 16, 1, 1, 0x11, 0]);
        for class in [0x00, 0x10] {
            j.extend([0xFF, 0xC4, 0x00, 0x14, class, 1]);
            j.extend([0u8; 15]);
            j.push(0x00);
        }
        if restart {
            j.extend([0xFF, 0xDD, 0x00, 0x04, 0x00, interval]);
        }
        j.extend([0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 63, 0]);
        if restart {
            j.extend([0x3F, 0xFF, 0xD0, 0x3F]); // 00 + pad, RST0, 00 + pad
        } else {
            j.push(0x0F); // 00 00 + pad
        }
        j.extend([0xFF, 0xD9]);
        j
    }

    #[test]
    fn restart_intervals_are_followed() {
        let plain = two_block_jpeg(false, 0);
        let rst = two_block_jpeg(true, 1);
        for j in [&plain, &rst] {
            assert!(jpeg_is_complete(j));
            assert!(baseline_scans_exact(j));
            let img = DynamicImage::from_decoder(JpegDecoder::new(Cursor::new(j)).unwrap());
            assert_eq!(img.unwrap().dimensions(), (16, 8));
        }
        // An RST where the interval says there is none: the blocks run into a marker.
        assert!(!baseline_scans_exact(&two_block_jpeg(true, 2)));
        // The interval says RST, but the data has none.
        let mut missing = rst.clone();
        let at = missing.windows(2).position(|w| w == [0xFF, 0xD0]).unwrap();
        missing.drain(at..at + 2);
        assert!(!baseline_scans_exact(&missing));
    }

    /// A hand-made baseline JPEG of `w` x `h` with components `(id, h, v)`. Each scan
    /// lists its component ids and carries `blocks` all-zero blocks (two bits each,
    /// one-code tables as in `two_block_jpeg`).
    fn handmade_jpeg(w: u16, h: u16, comps: &[(u8, u8, u8)], scans: &[(&[u8], usize)]) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00];
        j.extend([1u8; 64]);
        let len = 8 + 3 * comps.len() as u16;
        j.extend([0xFF, 0xC0]);
        j.extend(len.to_be_bytes());
        j.push(8);
        j.extend(h.to_be_bytes());
        j.extend(w.to_be_bytes());
        j.push(comps.len() as u8);
        for &(id, hs, vs) in comps {
            j.extend([id, hs << 4 | vs, 0]);
        }
        for class in [0x00, 0x10] {
            j.extend([0xFF, 0xC4, 0x00, 0x14, class, 1]);
            j.extend([0u8; 15]);
            j.push(0x00);
        }
        for &(ids, blocks) in scans {
            let len = 6 + 2 * ids.len() as u16;
            j.extend([0xFF, 0xDA]);
            j.extend(len.to_be_bytes());
            j.push(ids.len() as u8);
            for &id in ids {
                j.extend([id, 0x00]);
            }
            j.extend([0, 63, 0]);
            let bits = 2 * blocks;
            j.extend(std::iter::repeat_n(0u8, bits / 8));
            if bits % 8 != 0 {
                j.push(0xFF >> (bits % 8));
            }
        }
        j.extend([0xFF, 0xD9]);
        j
    }

    #[test]
    fn subsampled_and_non_interleaved_block_counts() {
        // Y 2x2, Cb and Cr 1x1 (4:2:0) at 17 x 9: 2 x 1 MCUs of 6 blocks interleaved;
        // alone, Y has 3 x 2 blocks and each chroma plane 2 x 1 (T.81 A.2.3, A.2.4).
        let comps = [(1, 2, 2), (2, 1, 1), (3, 1, 1)];
        let ok =
            |scans: &[(&[u8], usize)]| baseline_scans_exact(&handmade_jpeg(17, 9, &comps, scans));
        assert!(ok(&[(&[1, 2, 3], 12)]));
        assert!(!ok(&[(&[1, 2, 3], 6)]));
        assert!(!ok(&[(&[1, 2, 3], 18)]));
        assert!(ok(&[(&[1], 6), (&[2], 2), (&[3], 2)]));
        // Padding bits are not checked (encoders differ), so extra blocks must spill
        // past the last byte to be seen: 10 Y blocks instead of 6.
        assert!(!ok(&[(&[1], 10), (&[2], 2), (&[3], 2)]));
        assert!(!ok(&[(&[1], 6), (&[2], 1), (&[3], 2)]));
        // A scan naming a component the frame does not have.
        assert!(!ok(&[(&[1, 2, 9], 12)]));
        let img = DynamicImage::from_decoder(
            JpegDecoder::new(Cursor::new(handmade_jpeg(
                17,
                9,
                &comps,
                &[(&[1, 2, 3], 12)],
            )))
            .unwrap(),
        );
        assert_eq!(img.unwrap().dimensions(), (17, 9));
    }

    /// (name, bytes, size, baseline).
    type Sample = (&'static str, &'static [u8], (u32, u32), bool);

    /// Real-encoder files (libjpeg-turbo `cjpeg`, see tests/data/README.md).
    const CJPEG: [Sample; 10] = [
        (
            "s420",
            include_bytes!("../../tests/data/s420_17x9.jpg"),
            (17, 9),
            true,
        ),
        (
            "s422",
            include_bytes!("../../tests/data/s422_33x17.jpg"),
            (33, 17),
            true,
        ),
        (
            "s440",
            include_bytes!("../../tests/data/s440_17x9.jpg"),
            (17, 9),
            true,
        ),
        (
            "s411",
            include_bytes!("../../tests/data/s411_33x17.jpg"),
            (33, 17),
            true,
        ),
        (
            "restart 1B",
            include_bytes!("../../tests/data/restart_1b_33x17.jpg"),
            (33, 17),
            true,
        ),
        (
            "restart 3",
            include_bytes!("../../tests/data/restart_3_33x17.jpg"),
            (33, 17),
            true,
        ),
        (
            "optimize",
            include_bytes!("../../tests/data/optimize_33x17.jpg"),
            (33, 17),
            true,
        ),
        (
            "non-interleaved",
            include_bytes!("../../tests/data/noninterleaved_33x17.jpg"),
            (33, 17),
            true,
        ),
        (
            "gray",
            include_bytes!("../../tests/data/gray_17x9.jpg"),
            (17, 9),
            true,
        ),
        (
            "progressive",
            include_bytes!("../../tests/data/progressive_33x17.jpg"),
            (33, 17),
            false,
        ),
    ];

    /// The first scan's entropy data: from the end of its SOS segment to the next marker.
    fn first_scan(j: &[u8]) -> (usize, usize) {
        let sos = j.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
        let start = sos + 2 + (usize::from(j[sos + 2]) << 8 | usize::from(j[sos + 3]));
        let mut end = start;
        while !(j[end] == 0xFF && j[end + 1] != 0 && !(0xD0..=0xD7).contains(&j[end + 1])) {
            end += 1;
        }
        (start, end)
    }

    #[test]
    fn real_encoder_files_are_accepted_and_decode() {
        for (name, j, size, baseline) in CJPEG {
            assert!(jpeg_is_complete(j), "{name}");
            assert!(baseline_scans_exact(j), "{name}");
            let progressive = j.windows(2).any(|w| w == [0xFF, 0xC2]);
            assert_eq!(progressive, !baseline, "{name}");
            let img = DynamicImage::from_decoder(JpegDecoder::new(Cursor::new(j)).unwrap());
            assert_eq!(img.unwrap().dimensions(), size, "{name}");
        }
    }

    #[test]
    fn real_encoder_files_with_zeroed_scans_are_rejected() {
        for (name, j, _, baseline) in CJPEG {
            if !baseline {
                continue; // progressive: EOI check only (known limit)
            }
            let (start, end) = first_scan(j);
            let len = end - start;
            let mut bad = j.to_vec();
            bad[start + len / 4..start + len * 3 / 4].fill(0);
            assert!(jpeg_is_complete(&bad), "{name}");
            assert!(!baseline_scans_exact(&bad), "{name}: zeroed scan accepted");
        }
    }

    #[test]
    fn non_baseline_frames_are_not_walked() {
        let mut j = jpeg(64, 48, true);
        let n = j.len();
        j[n / 4..n * 3 / 4].fill(0);
        let sof = j.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        j[sof + 1] = 0xC2; // now claims to be progressive
        assert!(baseline_scans_exact(&j));
    }

    #[test]
    fn hostile_tables_and_frames_are_rejected() {
        let j = jpeg(16, 16, true);
        // An over-full Huffman table (three 1-bit codes).
        let dht = j.windows(2).position(|w| w == [0xFF, 0xC4]).unwrap();
        let mut bad = j.clone();
        bad[dht + 5] = 3;
        assert!(!baseline_scans_exact(&bad));
        // A zero height (DNL) frame.
        let sof = j.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        let mut bad = j.clone();
        bad[sof + 5..sof + 7].fill(0);
        assert!(!baseline_scans_exact(&bad));
        // Huge declared size with the same small data: runs out of bits fast.
        let mut bad = j;
        bad[sof + 5..sof + 9].fill(0xFF);
        assert!(!baseline_scans_exact(&bad));
    }

    #[test]
    fn flate_must_end_cleanly() {
        let raw: Vec<u8> = (0..4096u32).map(|i| (i * 31 % 251) as u8).collect();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut z, &raw).unwrap();
        let good = z.finish().unwrap();
        assert_eq!(inflate_exact(&good, 4096, 1 << 20), Some(raw.clone()));
        // The first `need` bytes still decode, but the checksum is wrong or missing.
        let mut bad_sum = good.clone();
        let n = bad_sum.len();
        bad_sum[n - 1] ^= 1;
        assert_eq!(inflate_exact(&bad_sum, 4096, 1 << 20), None);
        assert_eq!(inflate_exact(&good[..n - 4], 4096, 1 << 20), None);
        // Extra samples are fine within the limit, not beyond it.
        assert_eq!(
            inflate_exact(&good, 1000, 1 << 20),
            Some(raw[..1000].to_vec())
        );
        assert_eq!(inflate_exact(&good, 1000, 4095), None);
    }
}
