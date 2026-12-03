//! Embedding of subset TrueType fonts as Type0 / CIDFontType2 lopdf objects.

use std::collections::{BTreeSet, HashMap};

use fonts::{FontClass, FontFace, Sfnt};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

use crate::{CoreError, CoreResult};

use super::content_stream::count_references;

const MAX_NESTING: usize = 64;
pub(super) const OCR_FALLBACK_GLYPH: char = '?';

/// A font embedded into a page: its `/Font` resource name and the CIDs (two-byte Identity-H
/// codes) to show each requested character with. Every character has its own CID, even when
/// it shares a glyph with another, so its ToUnicode entry is never lost.
pub(crate) struct Embedded {
    pub resource: Vec<u8>,
    pub codes: HashMap<char, u16>,
}

fn refused(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn parse_error(_: lopdf::Error) -> CoreError {
    // Parser diagnostics can contain arbitrary data from the PDF.
    refused("Cannot safely add a font to the PDF page resources")
}

/// Embed the subset of `face` covering `chars` (and a space) into `doc` and register it in
/// the page's `/Font` resources, copying any resource dictionary the page shares.
pub(crate) fn embed_subset(
    doc: &mut Document,
    page_id: ObjectId,
    face: &FontFace,
    chars: &BTreeSet<char>,
) -> CoreResult<Embedded> {
    // Everything that can refuse runs before the first object is added, so a refusal
    // leaves `doc` exactly as it was.
    check_face(face)?;
    let slot = ResourceSlot::plan(doc, page_id, "Font", "PE")?;
    let (font, codes) = add_font(doc, face, chars, |ch| ch)?;
    let resource = slot.register(doc, font);
    Ok(Embedded { resource, codes })
}

/// Invisible OCR needs Unicode mappings even when the font lacks a drawable glyph. The font
/// is added once for a whole batch; [`register_font`] puts it on each page.
pub(crate) fn add_invisible_font(
    doc: &mut Document,
    face: &FontFace,
    chars: &BTreeSet<char>,
) -> CoreResult<(ObjectId, HashMap<char, u16>)> {
    check_face(face)?;
    let missing: BTreeSet<_> = face.missing(chars).into_iter().collect();
    add_font(doc, face, chars, |ch| {
        if missing.contains(&ch) {
            OCR_FALLBACK_GLYPH
        } else {
            ch
        }
    })
}

/// Name `font` in the page's `/Font` resources, copying any dictionary the page shares.
pub(crate) fn register_font(
    doc: &mut Document,
    page_id: ObjectId,
    font: ObjectId,
) -> CoreResult<Vec<u8>> {
    Ok(ResourceSlot::plan(doc, page_id, "Font", "PE")?.register(doc, font))
}

fn check_face(face: &FontFace) -> CoreResult<()> {
    if face.postscript_name.is_empty() {
        return Err(refused("The font has no PostScript name"));
    }
    Ok(())
}

fn add_font(
    doc: &mut Document,
    face: &FontFace,
    chars: &BTreeSet<char>,
    glyph_char: impl Fn(char) -> char,
) -> CoreResult<(ObjectId, HashMap<char, u16>)> {
    if doc.max_id > u32::MAX - 6 {
        return Err(refused("Cannot allocate PDF font objects"));
    }
    let mut chars = chars.clone();
    chars.insert(' ');
    let glyph_chars = chars.iter().copied().map(&glyph_char).collect();
    let program = face
        .subset(&glyph_chars)
        .map_err(|_| refused("Cannot embed a subset of the font"))?;
    let subset = Sfnt::parse(&program, 0).map_err(|_| refused("The font subset is unreadable"))?;
    let source =
        Sfnt::parse(face.bytes(), face.index()).map_err(|_| refused("The font is unreadable"))?;

    let (codes, cid_to_gid) = assign_cids(&chars, |ch| subset.glyph_index(glyph_char(ch)))?;
    let mut widths = BTreeSet::new();
    let subset_em = f64::from(subset.units_per_em());
    for (&ch, &cid) in &codes {
        let gid = subset
            .glyph_index(glyph_char(ch))
            .ok_or_else(|| refused("The font subset lost a glyph"))?;
        let advance = subset
            .glyph_hor_advance(gid)
            .ok_or_else(|| refused("The font subset lost a glyph width"))?;
        widths.insert((
            cid,
            (f64::from(advance) * 1000.0 / subset_em).round() as i64,
        ));
    }
    let mut cid_to_gid = Stream::new(Dictionary::new(), cid_to_gid);
    cid_to_gid.compress().map_err(parse_error)?;

    let base_font = format!("{}+{}", subset_tag(&chars), face.postscript_name).into_bytes();
    let length1 = i64::try_from(program.len()).map_err(|_| refused("The font is too large"))?;
    let mut font_file = Stream::new(dictionary! { "Length1" => length1 }, program);
    font_file.compress().map_err(parse_error)?;
    let mut to_unicode = Stream::new(Dictionary::new(), to_unicode_cmap(&codes));
    to_unicode.compress().map_err(parse_error)?;
    let descriptor = descriptor(face, &source, base_font.clone());
    let widths: Vec<Object> = widths
        .into_iter()
        .flat_map(|(cid, width)| [i64::from(cid).into(), vec![width.into()].into()])
        .collect();

    let font_file = doc.add_object(font_file);
    let mut descriptor = descriptor;
    descriptor.set("FontFile2", font_file);
    let descriptor = doc.add_object(descriptor);
    let cid_to_gid = doc.add_object(cid_to_gid);
    let cid_font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "CIDFontType2",
        "BaseFont" => Object::Name(base_font.clone()),
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0,
        },
        "FontDescriptor" => descriptor,
        "CIDToGIDMap" => cid_to_gid,
        "DW" => 1000,
        "W" => widths,
    });
    let to_unicode = doc.add_object(to_unicode);
    let type0 = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => Object::Name(base_font),
        "Encoding" => "Identity-H",
        "DescendantFonts" => vec![Object::Reference(cid_font)],
        "ToUnicode" => to_unicode,
    });
    Ok((type0, codes))
}

/// Six uppercase letters that depend only on the subset's characters.
fn subset_tag(chars: &BTreeSet<char>) -> String {
    // FNV-1a: stable across builds, unlike `DefaultHasher`.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in chars.iter().flat_map(|&ch| u32::from(ch).to_le_bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (0..6)
        .map(|_| {
            let letter = char::from(b'A' + (hash % 26) as u8);
            hash /= 26;
            letter
        })
        .collect()
}

fn descriptor(face: &FontFace, source: &Sfnt<'_>, base_font: Vec<u8>) -> Dictionary {
    let em = f64::from(source.units_per_em());
    let scale = |value: i16| (f64::from(value) * 1000.0 / em).round() as i64;
    let mut flags = 1 << 5; // Nonsymbolic
    match fonts::classify(&face.family) {
        FontClass::Serif => flags |= 1 << 1,
        FontClass::Mono => flags |= 1,
        FontClass::Sans => {}
    }
    if face.italic {
        flags |= 1 << 6;
    }
    let [x_min, y_min, x_max, y_max] = source.global_bounding_box();
    dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => Object::Name(base_font),
        "Flags" => flags,
        "FontBBox" => vec![
            scale(x_min).into(),
            scale(y_min).into(),
            scale(x_max).into(),
            scale(y_max).into(),
        ],
        "ItalicAngle" => source.italic_angle(),
        "Ascent" => scale(source.ascender()),
        "Descent" => scale(source.descender()),
        "CapHeight" => scale(source.capital_height().unwrap_or(source.ascender())),
        "StemV" => 80,
    }
}

/// One CID per character, from 1 in character order (CID 0 stays `.notdef`), and the
/// `/CIDToGIDMap` stream bytes: a big-endian glyph id for each CID from 0.
fn assign_cids(
    chars: &BTreeSet<char>,
    glyph: impl Fn(char) -> Option<u16>,
) -> CoreResult<(HashMap<char, u16>, Vec<u8>)> {
    if chars.len() >= usize::from(u16::MAX) {
        return Err(refused("The text uses too many distinct characters"));
    }
    let mut codes = HashMap::with_capacity(chars.len());
    let mut map = vec![0; 2];
    for (cid, &ch) in (1u16..).zip(chars) {
        let gid = glyph(ch).ok_or_else(|| refused("The font subset lost a glyph"))?;
        codes.insert(ch, cid);
        map.extend(gid.to_be_bytes());
    }
    Ok((codes, map))
}

fn to_unicode_cmap(codes: &HashMap<char, u16>) -> Vec<u8> {
    let mut entries: Vec<_> = codes.iter().map(|(&ch, &cid)| (cid, ch)).collect();
    entries.sort_unstable();
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    for chunk in entries.chunks(100) {
        cmap.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for &(cid, ch) in chunk {
            let mut units = [0; 2];
            let utf16: String = ch
                .encode_utf16(&mut units)
                .iter()
                .map(|unit| format!("{unit:04X}"))
                .collect();
            cmap.push_str(&format!("<{cid:04X}> <{utf16}>\n"));
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    cmap.into_bytes()
}

/// Where a new resource goes in one category (`/Font`, `/XObject`, ...) of a page's effective
/// resources, resolved and validated without changing the document.
pub(crate) struct ResourceSlot {
    /// The unused name the resource will get.
    pub resource: Vec<u8>,
    category: &'static str,
    /// The page dictionary `plan` read: `page_id`'s object after following references.
    page_dict_id: ObjectId,
    page: Dictionary,
    resources_id: Option<ObjectId>,
    resources: Dictionary,
    category_id: Option<ObjectId>,
    category_dict: Dictionary,
    private_resources: bool,
    private_category: bool,
}

impl ResourceSlot {
    /// Resolve the page's Resources (its own or the nearest ancestor's) and `category`
    /// dictionaries, decide which are private to the page, and pick the lowest unused
    /// `<prefix><n>`. Refuses shapes it cannot safely extend.
    pub(crate) fn plan(
        doc: &Document,
        page_id: ObjectId,
        category: &'static str,
        prefix: &str,
    ) -> CoreResult<Self> {
        let unsupported = || refused(&format!("The page has an unsupported {category} resource"));
        // Dereference exactly as `Document::get_dictionary` does, remembering which object
        // holds the dictionary so `register` writes back to that same object.
        let entry = doc
            .objects
            .get(&page_id)
            .ok_or_else(|| refused("The page is missing"))?;
        let (last, page) = doc.dereference(entry).map_err(parse_error)?;
        let page_dict_id = last.unwrap_or(page_id);
        let page = page.as_dict().map_err(parse_error)?;
        let mut node = page;
        let mut own = true;
        let mut resources_entry = None;
        for _ in 0..MAX_NESTING {
            if let Ok(entry) = node.get(b"Resources") {
                resources_entry = Some(entry);
                break;
            }
            let Ok(parent) = node.get(b"Parent").and_then(Object::as_reference) else {
                break;
            };
            node = doc.get_dictionary(parent).map_err(parse_error)?;
            own = false;
        }
        let (resources_id, resources) = match resources_entry {
            None => (None, Dictionary::new()),
            Some(Object::Dictionary(dict)) => (None, dict.clone()),
            Some(Object::Reference(id)) => match doc.objects.get(id) {
                Some(Object::Dictionary(dict)) => (Some(*id), dict.clone()),
                _ => return Err(refused("The page has unsupported Resources")),
            },
            Some(_) => return Err(refused("The page has unsupported Resources")),
        };
        let (category_id, category_dict) = match resources.get(category.as_bytes()) {
            Err(_) => (None, Dictionary::new()),
            Ok(Object::Dictionary(dict)) => (None, dict.clone()),
            Ok(Object::Reference(id)) => match doc.objects.get(id) {
                Some(Object::Dictionary(dict)) => (Some(*id), dict.clone()),
                _ => return Err(unsupported()),
            },
            Ok(_) => return Err(unsupported()),
        };

        let mut counts: HashMap<ObjectId, u8> = resources_id
            .iter()
            .chain(&category_id)
            .map(|&id| (id, 0))
            .collect();
        for object in doc
            .objects
            .values()
            .chain(doc.trailer.iter().map(|(_, object)| object))
        {
            count_references(object, &mut counts);
        }
        let unique = |id: Option<ObjectId>| id.is_some_and(|id| counts.get(&id) == Some(&1));
        // Resources the page alone owns: written in it, or an object only it refers to.
        let private_resources = own && (resources_id.is_none() || unique(resources_id));
        // A category dictionary reached through copied Resources stays shared with the original.
        let private_category = private_resources && unique(category_id);

        let resource = (1u32..)
            .map(|n| format!("{prefix}{n}").into_bytes())
            .find(|name| !category_dict.has(name))
            .expect("a resource dictionary has finitely many names");
        Ok(Self {
            resource,
            category,
            page_dict_id,
            page: page.clone(),
            resources_id,
            resources,
            category_id,
            category_dict,
            private_resources,
            private_category,
        })
    }

    /// Add `object` under the planned name, giving the page private copies of shared or
    /// inherited dictionaries. `doc` must be the document the slot was planned on; every
    /// write replaces an object `plan` read, so nothing here can fail.
    pub(crate) fn register(self, doc: &mut Document, object: ObjectId) -> Vec<u8> {
        let Self {
            resource,
            category,
            page_dict_id,
            mut page,
            resources_id,
            mut resources,
            category_id,
            mut category_dict,
            private_resources,
            private_category,
        } = self;
        category_dict.set(resource.clone(), Object::Reference(object));
        if let Some(id) = category_id.filter(|_| private_category) {
            doc.objects.insert(id, Object::Dictionary(category_dict));
            return resource;
        }
        resources.set(category, category_dict);
        match resources_id.filter(|_| private_resources) {
            Some(id) => {
                doc.objects.insert(id, Object::Dictionary(resources));
            }
            None => {
                page.set("Resources", resources);
                doc.objects.insert(page_dict_id, Object::Dictionary(page));
            }
        }
        resource
    }
}

#[cfg(test)]
mod tests {
    use fonts::{bundled, FontClass, FontFace};
    use lopdf::content::{Content, Operation};
    use lopdf::{dictionary, Dictionary, Object, Stream, StringFormat};

    use super::*;
    use crate::text::test_support::worker;
    use crate::{DocWorker, TileRequest};

    const TEXT: &str = "Привет, мир ёЁй";

    fn chars(text: &str) -> BTreeSet<char> {
        text.chars().collect()
    }

    fn noto_sans() -> FontFace {
        bundled(FontClass::Sans, false, false)
    }

    /// A document whose pages share `resources` (or each get a fresh empty one).
    fn document(pages: usize, resources: Option<Dictionary>) -> (Document, Vec<ObjectId>) {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let shared = resources.map(|dict| doc.add_object(dict));
        let mut kids = Vec::new();
        for _ in 0..pages {
            let content = doc.add_object(Stream::new(Dictionary::new(), Vec::new()));
            let resources =
                shared.map_or_else(|| Object::Dictionary(Dictionary::new()), Object::Reference);
            kids.push(doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Contents" => content,
                "Resources" => resources,
            }));
        }
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => kids.iter().copied().map(Object::Reference).collect::<Vec<_>>(),
                "Count" => i64::try_from(pages).unwrap(),
            }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        (doc, kids)
    }

    fn show(doc: &mut Document, page: ObjectId, embedded: &Embedded, text: &str) {
        let glyphs = text
            .chars()
            .flat_map(|ch| embedded.codes[&ch].to_be_bytes())
            .collect();
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new(
                    "Tf",
                    vec![Object::Name(embedded.resource.clone()), 12.into()],
                ),
                Operation::new("Td", vec![72.into(), 700.into()]),
                Operation::new(
                    "Tj",
                    vec![Object::String(glyphs, StringFormat::Hexadecimal)],
                ),
                Operation::new("ET", vec![]),
            ],
        };
        let contents = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Contents")
            .unwrap()
            .as_reference()
            .unwrap();
        doc.objects.insert(
            contents,
            Object::Stream(Stream::new(Dictionary::new(), content.encode().unwrap())),
        );
    }

    fn save(doc: &mut Document) -> Vec<u8> {
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    fn page_fonts(doc: &Document, page: ObjectId) -> Dictionary {
        let resources = doc.get_dictionary(page).unwrap().get(b"Resources").unwrap();
        let resources = doc.dereference(resources).unwrap().1.as_dict().unwrap();
        let fonts = resources.get(b"Font").unwrap();
        doc.dereference(fonts).unwrap().1.as_dict().unwrap().clone()
    }

    fn embed_text(doc: &mut Document, page: ObjectId) -> Embedded {
        embed_subset(doc, page, &noto_sans(), &chars(TEXT)).unwrap()
    }

    #[test]
    fn embedded_cyrillic_subset_extracts_with_lopdf() {
        let (mut doc, pages) = document(1, None);
        let embedded = embed_text(&mut doc, pages[0]);
        assert_eq!(embedded.resource, b"PE1");
        show(&mut doc, pages[0], &embedded, TEXT);
        let reopened = Document::load_mem(&save(&mut doc)).unwrap();
        let text = reopened.extract_text(&[1]).unwrap();
        assert!(text.contains(TEXT), "{text:?}");
    }

    #[test]
    fn characters_sharing_a_glyph_get_distinct_codes_and_text() {
        // A system font may draw Latin "A" and Cyrillic "А" (or a space and U+00A0) with one
        // glyph. Each character must still extract as itself, so each gets its own CID.
        let gids = |ch: char| match ch {
            'A' | '\u{410}' => Some(7),
            ' ' | '\u{A0}' => Some(3),
            'b' => Some(9),
            _ => None,
        };
        let (codes, cid_to_gid) = assign_cids(&chars("A\u{410} \u{A0}b"), gids).unwrap();
        let distinct: BTreeSet<u16> = codes.values().copied().collect();
        assert_eq!(distinct.len(), 5);
        assert!(!distinct.contains(&0), "CID 0 stays .notdef");
        for (ch, cid) in &codes {
            let at = 2 * usize::from(*cid);
            let gid = u16::from_be_bytes([cid_to_gid[at], cid_to_gid[at + 1]]);
            assert_eq!(Some(gid), gids(*ch), "{ch:?}");
        }
        let cmap = String::from_utf8(to_unicode_cmap(&codes)).unwrap();
        for (ch, cid) in &codes {
            let unit = u32::from(*ch);
            assert!(
                cmap.contains(&format!("<{cid:04X}> <{unit:04X}>")),
                "{ch:?}\n{cmap}"
            );
        }
    }

    #[test]
    fn a_missing_glyph_is_refused() {
        assert!(assign_cids(&chars("ab"), |ch| (ch == 'a').then_some(1)).is_err());
    }

    #[test]
    fn subset_font_adds_less_than_60_kb() {
        let (mut doc, pages) = document(1, None);
        let original = save(&mut doc.clone()).len();
        embed_text(&mut doc, pages[0]);
        let added = save(&mut doc).len() - original;
        assert!(added < 60_000, "{added} bytes");
    }

    #[test]
    fn shared_resources_are_copied_not_mutated() {
        let font =
            dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" };
        let (mut doc, pages) = document(
            2,
            Some(dictionary! { "Font" => dictionary! { "F1" => font } }),
        );
        let shared = doc
            .get_dictionary(pages[1])
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .clone();
        let embedded = embed_text(&mut doc, pages[0]);
        assert_eq!(embedded.resource, b"PE1");
        assert!(page_fonts(&doc, pages[0]).has(b"PE1"));
        assert!(page_fonts(&doc, pages[0]).has(b"F1"));
        assert!(!page_fonts(&doc, pages[1]).has(b"PE1"));
        assert_eq!(
            doc.get_dictionary(pages[1])
                .unwrap()
                .get(b"Resources")
                .unwrap(),
            &shared
        );
    }

    #[test]
    fn shared_font_dict_is_copied_and_inherited_resources_are_private() {
        // A Font dict shared by reference between two private Resources dicts.
        let (mut doc, pages) = document(2, None);
        let fonts = doc.add_object(dictionary! { "F1" => dictionary! { "Type" => "Font" } });
        for &page in &pages {
            doc.get_dictionary_mut(page)
                .unwrap()
                .set("Resources", dictionary! { "Font" => fonts });
        }
        assert_eq!(embed_text(&mut doc, pages[0]).resource, b"PE1");
        assert!(page_fonts(&doc, pages[0]).has(b"F1"));
        assert!(!doc.get_dictionary(fonts).unwrap().has(b"PE1"));

        // Resources inherited from the Pages node.
        let (mut doc, pages) = document(2, None);
        let parent = doc
            .get_dictionary(pages[0])
            .unwrap()
            .get(b"Parent")
            .unwrap()
            .as_reference()
            .unwrap();
        for &page in &pages {
            doc.get_dictionary_mut(page).unwrap().remove(b"Resources");
        }
        doc.get_dictionary_mut(parent).unwrap().set(
            "Resources",
            dictionary! { "Font" => dictionary! { "PE1" => dictionary! {} } },
        );
        assert_eq!(embed_text(&mut doc, pages[1]).resource, b"PE2");
        assert!(page_fonts(&doc, pages[1]).has(b"PE1"));
        assert!(!doc.get_dictionary(pages[0]).unwrap().has(b"Resources"));
        let inherited = doc
            .get_dictionary(parent)
            .unwrap()
            .get(b"Resources")
            .unwrap();
        assert!(!inherited
            .as_dict()
            .unwrap()
            .get(b"Font")
            .unwrap()
            .as_dict()
            .unwrap()
            .has(b"PE2"));
    }

    #[test]
    fn resource_name_avoids_existing_names() {
        let (mut doc, pages) = document(1, None);
        doc.get_dictionary_mut(pages[0]).unwrap().set(
            "Resources",
            dictionary! { "Font" => dictionary! { "PE1" => dictionary! {} } },
        );
        assert_eq!(embed_text(&mut doc, pages[0]).resource, b"PE2");
        assert_eq!(embed_text(&mut doc, pages[0]).resource, b"PE3");
    }

    fn assert_refused_untouched(doc: &mut Document, page: ObjectId, face: &FontFace) {
        let before = (doc.objects.clone(), doc.max_id);
        assert!(matches!(
            embed_subset(doc, page, face, &chars(TEXT)),
            Err(CoreError::InvalidRequest(_))
        ));
        assert_eq!((doc.objects.len(), doc.max_id), (before.0.len(), before.1));
        assert_eq!(doc.objects, before.0);
    }

    #[test]
    fn resources_reference_to_reference_is_refused_without_changes() {
        let (mut doc, pages) = document(1, None);
        let inner = doc.add_object(Dictionary::new());
        let outer = doc.add_object(Object::Reference(inner));
        doc.get_dictionary_mut(pages[0])
            .unwrap()
            .set("Resources", outer);
        assert_refused_untouched(&mut doc, pages[0], &noto_sans());
    }

    #[test]
    fn non_dictionary_font_resource_is_refused_without_changes() {
        let (mut doc, pages) = document(1, None);
        doc.get_dictionary_mut(pages[0])
            .unwrap()
            .set("Resources", dictionary! { "Font" => 5 });
        assert_refused_untouched(&mut doc, pages[0], &noto_sans());
        let fonts = doc.add_object(Object::Integer(5));
        doc.get_dictionary_mut(pages[0])
            .unwrap()
            .set("Resources", dictionary! { "Font" => fonts });
        assert_refused_untouched(&mut doc, pages[0], &noto_sans());
    }

    #[test]
    fn empty_postscript_name_is_refused_without_changes() {
        let (mut doc, pages) = document(1, None);
        let mut face = noto_sans();
        face.postscript_name.clear();
        assert_refused_untouched(&mut doc, pages[0], &face);
    }

    #[test]
    fn page_id_that_references_the_page_dictionary_embeds_into_it() {
        // `Kids` may point at an object that is itself a reference to the page.
        let (mut doc, pages) = document(1, None);
        let alias = doc.add_object(Object::Reference(pages[0]));
        let parent = doc
            .get_dictionary(pages[0])
            .unwrap()
            .get(b"Parent")
            .unwrap()
            .as_reference()
            .unwrap();
        doc.get_dictionary_mut(parent)
            .unwrap()
            .set("Kids", vec![Object::Reference(alias)]);
        let embedded = embed_text(&mut doc, alias);
        assert_eq!(embedded.resource, b"PE1");
        assert_eq!(doc.objects[&alias], Object::Reference(pages[0]));
        assert!(page_fonts(&doc, pages[0]).has(b"PE1"));
        show(&mut doc, pages[0], &embedded, TEXT);
        let reopened = Document::load_mem(&save(&mut doc)).unwrap();
        assert!(reopened.extract_text(&[1]).unwrap().contains(TEXT));
    }

    #[test]
    fn widths_match_face_advances() {
        let (mut doc, pages) = document(1, None);
        let embedded = embed_text(&mut doc, pages[0]);
        let type0 = page_fonts(&doc, pages[0]);
        let type0 = doc
            .get_dictionary(type0.get(b"PE1").unwrap().as_reference().unwrap())
            .unwrap();
        let descendant = type0.get(b"DescendantFonts").unwrap().as_array().unwrap()[0]
            .as_reference()
            .unwrap();
        let widths = doc
            .get_dictionary(descendant)
            .unwrap()
            .get(b"W")
            .unwrap()
            .as_array()
            .unwrap();
        let cid = i64::from(embedded.codes[&'П']);
        let width = widths
            .chunks(2)
            .find(|pair| pair[0].as_i64().unwrap() == cid)
            .map(|pair| pair[1].as_array().unwrap()[0].as_float().unwrap())
            .expect("W entry for П");
        let expected = noto_sans().advance_em('П').unwrap() * 1000.0;
        assert!((width - expected).abs() <= 1.0, "{width} vs {expected}");
        assert_eq!(widths.len(), 2 * chars(&format!("{TEXT} ")).len());
    }

    #[test]
    fn descriptor_names_a_tagged_subset_with_style_flags() {
        let (mut doc, pages) = document(1, None);
        let face = bundled(FontClass::Serif, false, true);
        let id = |doc: &Document| {
            let fonts = page_fonts(doc, pages[0]);
            let type0 = doc
                .get_dictionary(fonts.get(b"PE1").unwrap().as_reference().unwrap())
                .unwrap();
            let cid = type0.get(b"DescendantFonts").unwrap().as_array().unwrap()[0]
                .as_reference()
                .unwrap();
            doc.get_dictionary(cid)
                .unwrap()
                .get(b"FontDescriptor")
                .unwrap()
                .as_reference()
                .unwrap()
        };
        embed_subset(&mut doc, pages[0], &face, &chars("Abc")).unwrap();
        let descriptor = doc.get_dictionary(id(&doc)).unwrap();
        let name = descriptor.get(b"FontName").unwrap().as_name().unwrap();
        let (tag, postscript) = name.split_at(7);
        assert!(
            tag[..6].iter().all(u8::is_ascii_uppercase) && tag[6] == b'+',
            "{name:?}"
        );
        assert_eq!(postscript, face.postscript_name.as_bytes());
        assert_eq!(
            descriptor.get(b"Flags").unwrap().as_i64().unwrap(),
            32 | 2 | 64
        );
        // The tag depends only on the characters.
        let (mut again, pages) = document(1, None);
        embed_subset(&mut again, pages[0], &face, &chars("cbA")).unwrap();
        let fonts = page_fonts(&again, pages[0]);
        let type0 = again
            .get_dictionary(fonts.get(b"PE1").unwrap().as_reference().unwrap())
            .unwrap();
        assert_eq!(type0.get(b"BaseFont").unwrap().as_name().unwrap(), name);
    }

    const SCALE: f32 = 3.0;

    /// Renders the top of page 1 of `bytes` at `SCALE` px per point, as luma.
    fn render(worker: &DocWorker, bytes: &[u8]) -> image::GrayImage {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("render.pdf");
        std::fs::write(&path, bytes).unwrap();
        let id = worker.open(path, None).unwrap().id;
        let png = worker
            .render_tile(TileRequest {
                doc: id,
                page: 0,
                scale: SCALE,
                x: 0,
                y: 0,
                w: 1836,
                h: 450,
            })
            .unwrap();
        worker.close(id).unwrap();
        image::load_from_memory(&png).unwrap().to_luma8()
    }

    #[test]
    fn pdfium_extracts_searches_and_renders_the_subset() {
        let (mut doc, pages) = document(1, None);
        let face = noto_sans();
        let embedded = embed_text(&mut doc, pages[0]);
        show(&mut doc, pages[0], &embedded, TEXT);
        let bytes = save(&mut doc);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("embedded.pdf");
        std::fs::write(&path, &bytes).unwrap();

        let worker = worker();
        let id = worker.open(path, None).unwrap().id;
        let text = format!("{:?}", worker.text_blocks(id, 0).unwrap());
        assert!(text.contains(TEXT), "{text}");
        assert_eq!(
            worker.search(id, "ПРИВЕТ, МИР ЁЁЙ".into()).unwrap().len(),
            1
        );
        worker.close(id).unwrap();

        // Ink spans the run's advance (less side bearings) from the text origin.
        let image = render(&worker, &bytes);
        let dark: Vec<u32> = image
            .enumerate_pixels()
            .filter(|(_, _, pixel)| pixel.0[0] < 128)
            .map(|(x, _, _)| x)
            .collect();
        assert!(dark.len() > 1_500, "{} dark pixels", dark.len());
        let ink = (dark.iter().max().unwrap() - dark.iter().min().unwrap()) as f32 / SCALE;
        let advance: f32 = TEXT
            .chars()
            .map(|ch| face.advance_em(ch).unwrap() * 12.0)
            .sum();
        assert!(
            (ink - advance).abs() < 3.0,
            "ink {ink}pt vs advance {advance}pt"
        );
        let left = *dark.iter().min().unwrap() as f32 / SCALE;
        assert!((left - 72.0).abs() < 2.0, "starts at {left}pt");

        // PDFium substitutes a font when the program is unusable, at the same advances;
        // the glyphs drawn must be the embedded program's, not that fallback's.
        let descriptor = doc
            .objects
            .values_mut()
            .filter_map(|object| object.as_dict_mut().ok())
            .find(|dict| dict.has(b"FontFile2"))
            .unwrap();
        descriptor.remove(b"FontFile2");
        let fallback = render(&worker, &save(&mut doc));
        let changed = image
            .pixels()
            .zip(fallback.pixels())
            .filter(|(a, b)| a.0[0].abs_diff(b.0[0]) > 64)
            .count();
        assert!(
            changed > dark.len() / 4,
            "{changed} of {} ink pixels differ",
            dark.len()
        );
    }
}
