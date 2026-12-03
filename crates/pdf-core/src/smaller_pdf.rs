use std::collections::{HashMap, HashSet, VecDeque};

use lopdf::{dictionary, Dictionary, Document, LoadOptions, Object, ObjectId, SaveOptions, Stream};

use crate::error::{CoreError, CoreResult};

const MIN_ESTIMATED_SAVINGS: usize = 24 * 1024;
const MAX_TREE_DEPTH: usize = 128;
pub(crate) const MAX_SMALLER_SOURCE_BYTES: usize = 64 * 1024 * 1024;

pub(crate) struct RasterImage {
    pub jpeg: Vec<u8>,
    pub grayscale: bool,
    pub width: u32,
    pub height: u32,
    /// Maps the image unit square into unrotated PDF page coordinates.
    pub matrix: [f32; 6],
}

pub(crate) struct RasterPlan {
    doc: Document,
    page_ids: Vec<ObjectId>,
    eligible: Vec<bool>,
    ranked_pages: Vec<u32>,
    tagged: bool,
}

impl RasterPlan {
    pub(crate) fn new(bytes: &[u8], password: Option<&str>) -> CoreResult<Self> {
        let limits = ::compress::Limits::default();
        if bytes.len() > MAX_SMALLER_SOURCE_BYTES {
            return Err(unavailable("this document is too large"));
        }

        let mut options = LoadOptions::with_password(password.unwrap_or_default());
        options.max_decompressed_size = Some(limits.max_stream_bytes);
        let mut doc =
            Document::load_mem_with_options(bytes, options).map_err(|error| match error {
                lopdf::Error::Decryption(_) | lopdf::Error::InvalidPassword => {
                    unavailable("this document could not be decrypted")
                }
                other => invalid_pdf(other),
            })?;
        if doc.is_encrypted() {
            return Err(unavailable("this document could not be decrypted"));
        }
        doc.catalog().map_err(invalid_pdf)?;
        refuse_signatures(&doc, bytes)?;
        let tagged = inspect_document(&doc)?;

        let pages = doc
            .catalog()
            .and_then(|catalog| catalog.get(b"Pages"))
            .and_then(Object::as_reference)
            .map_err(invalid_pdf)?;
        let mut tree = PageTree::default();
        tree.read(&doc, pages, None, None, 0)?;
        if tree.page_ids.is_empty() {
            return Err(unavailable("no pages could be identified"));
        }
        let eligible: Vec<_> = tree
            .page_ids
            .iter()
            .map(|&id| {
                let page = doc.get_dictionary(id).map_err(invalid_pdf)?;
                Ok(!page.has(b"AA")
                    && match non_null(&doc, page, b"Annots") {
                        Ok(None) => true,
                        Ok(Some(Object::Array(annotations))) => annotations.is_empty(),
                        _ => false,
                    })
            })
            .collect::<CoreResult<_>>()?;

        tree.materialize_resources(&mut doc)?;
        let sizes = exclusive_stream_bytes(&doc, &tree.page_ids);
        let mut ranked_pages: Vec<_> = (0..tree.page_ids.len())
            .filter(|&page| eligible[page] && sizes[page] >= MIN_ESTIMATED_SAVINGS)
            .map(|page| page as u32)
            .collect();
        ranked_pages.sort_unstable_by_key(|&page| (std::cmp::Reverse(sizes[page as usize]), page));

        Ok(Self {
            doc,
            page_ids: tree.page_ids,
            eligible,
            ranked_pages,
            tagged,
        })
    }

    pub(crate) fn pages(&self) -> &[u32] {
        &self.ranked_pages
    }

    pub(crate) fn tagged(&self) -> bool {
        self.tagged
    }

    pub(crate) fn build(&self, replacements: &[(u32, &RasterImage)]) -> CoreResult<Vec<u8>> {
        let mut unique = HashSet::new();
        for &(page, raster) in replacements {
            if self.eligible.get(page as usize) != Some(&true) || !unique.insert(page) {
                return Err(unavailable("a selected page cannot be replaced"));
            }
            let [a, b, c, d, _, _] = raster.matrix;
            let determinant = f64::from(a) * f64::from(d) - f64::from(b) * f64::from(c);
            if determinant == 0.0
                || raster.jpeg.is_empty()
                || raster.width == 0
                || raster.height == 0
                || raster.matrix.iter().any(|v| !v.is_finite())
            {
                return Err(unavailable("a selected page could not be rendered"));
            }
        }

        let mut doc = self.doc.clone();
        for &(page, raster) in replacements {
            replace_page(&mut doc, self.page_ids[page as usize], raster)?;
        }
        if self.tagged && !replacements.is_empty() {
            clear_tags(&mut doc)?;
        }
        doc.prune_objects();
        let options = SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .compression_level(9)
            .build();
        let mut bytes = Vec::new();
        doc.save_with_options(&mut bytes, options)
            .map_err(|error| CoreError::Io(error.to_string()))?;
        Ok(bytes)
    }
}

fn unavailable(reason: &str) -> CoreError {
    CoreError::InvalidRequest(format!("Smaller PDF copy is unavailable because {reason}."))
}

fn invalid_pdf(error: lopdf::Error) -> CoreError {
    CoreError::InvalidPdf(error.to_string())
}

fn non_null<'a>(
    doc: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> lopdf::Result<Option<&'a Object>> {
    let Ok(value) = dict.get(key) else {
        return Ok(None);
    };
    let (_, value) = doc.dereference(value)?;
    Ok((!matches!(value, Object::Null)).then_some(value))
}

fn inspect_document(doc: &Document) -> CoreResult<bool> {
    let catalog = doc.catalog().map_err(invalid_pdf)?;
    let is_marked = doc
        .get_dict_in_dict(catalog, b"MarkInfo")
        .and_then(|mark_info| mark_info.get_deref(b"Marked", doc))
        .and_then(Object::as_bool)
        .unwrap_or(false);
    let mut tagged = catalog.has(b"StructTreeRoot") || is_marked;
    // Signatures are checked by `refuse_signatures`; only the XFA check is left here.
    if let Ok(Some(Object::Dictionary(form))) = non_null(doc, catalog, b"AcroForm") {
        if non_null(doc, form, b"XFA")
            .map_err(|_| unavailable("the document's form could not be verified"))?
            .is_some()
        {
            return Err(unavailable("the document contains an XFA form"));
        }
    }

    let mut seen = HashSet::new();
    let mut pending: Vec<_> = doc.trailer.iter().map(|(_, value)| value).collect();
    while let Some(object) = pending.pop() {
        let dict = match object {
            Object::Reference(id) if seen.insert(*id) => {
                pending.extend(doc.objects.get(id));
                continue;
            }
            Object::Array(array) => {
                pending.extend(array);
                continue;
            }
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        let name = |key: &[u8]| dict.get_deref(key, doc).and_then(Object::as_name).ok();
        if matches!(name(b"Type"), Some(b"OCG" | b"OCMD"))
            || dict.has(b"OCProperties")
            || dict.has(b"OC")
        {
            return Err(unavailable("the document contains optional content layers"));
        }
        if name(b"Type") == Some(b"EmbeddedFile")
            || name(b"Subtype") == Some(b"FileAttachment")
            || [b"EmbeddedFiles".as_slice(), b"EF", b"AF", b"Collection"]
                .iter()
                .any(|key| dict.has(key))
        {
            return Err(unavailable("the document contains embedded attachments"));
        }
        tagged |= dict.has(b"StructParent") || dict.has(b"StructParents");
        pending.extend(dict.iter().map(|(_, value)| value));
    }
    Ok(tagged)
}

/// Refuses every document whose shared signature state is not `None`: an empty
/// signature field, any signature, or a state that cannot be verified.
fn refuse_signatures(doc: &Document, bytes: &[u8]) -> CoreResult<()> {
    refuse_signature_state(::sign::signature_state_of(doc, bytes))
}

pub(crate) fn refuse_signature_state(state: ::sign::SignatureState) -> CoreResult<()> {
    use ::sign::SignatureState;
    match state {
        SignatureState::None => Ok(()),
        SignatureState::EmptyField => Err(unavailable(
            "the document contains a digital signature field",
        )),
        SignatureState::Signed(_) => Err(unavailable("the document contains digital signatures")),
        SignatureState::Unreadable => Err(unavailable(
            "the document's digital signature state could not be verified",
        )),
    }
}

#[derive(Default)]
struct PageTree {
    seen: HashSet<ObjectId>,
    page_ids: Vec<ObjectId>,
    resource_branches: Vec<ObjectId>,
    inherited_resources: Vec<(ObjectId, ObjectId)>,
}

impl PageTree {
    fn read(
        &mut self,
        doc: &Document,
        id: ObjectId,
        parent: Option<ObjectId>,
        ancestor_resources: Option<ObjectId>,
        depth: usize,
    ) -> CoreResult<usize> {
        let tree_error = || unavailable("the page tree could not be verified");
        if depth >= MAX_TREE_DEPTH || !self.seen.insert(id) {
            return Err(tree_error());
        }
        // A page must have its own stable object ID for named and explicit destinations.
        let object = doc.objects.get(&id).ok_or_else(tree_error)?;
        let node = object.as_dict().map_err(|_| tree_error())?;
        if let Some(parent) = parent {
            if node.get(b"Parent").and_then(Object::as_reference).ok() != Some(parent) {
                return Err(tree_error());
            }
        }
        let resources = non_null(doc, node, b"Resources").map_err(|_| tree_error())?;
        if let Some(resources) = resources {
            resources.as_dict().map_err(|_| tree_error())?;
        }
        let node_type = node
            .get_deref(b"Type", doc)
            .and_then(Object::as_name)
            .map_err(|_| tree_error())?;
        match node_type {
            b"Page" if parent.is_some() => {
                self.page_ids.push(id);
                if let Some(source) = ancestor_resources.filter(|_| resources.is_none()) {
                    self.inherited_resources.push((id, source));
                }
                Ok(1)
            }
            b"Pages" => {
                let inherited = if resources.is_some() {
                    self.resource_branches.push(id);
                    Some(id)
                } else {
                    ancestor_resources
                };
                let kids = node
                    .get_deref(b"Kids", doc)
                    .and_then(Object::as_array)
                    .map_err(|_| tree_error())?;
                let mut count = 0;
                for kid in kids {
                    let kid = kid.as_reference().map_err(|_| tree_error())?;
                    count += self.read(doc, kid, Some(id), inherited, depth + 1)?;
                }
                let declared = node
                    .get_deref(b"Count", doc)
                    .and_then(Object::as_i64)
                    .map_err(|_| tree_error())?;
                if i64::try_from(count) != Ok(declared) {
                    return Err(tree_error());
                }
                Ok(count)
            }
            _ => Err(tree_error()),
        }
    }

    /// Give inheriting pages references to their effective resource dictionary. This lets
    /// pruning release inherited resources after the last page using them is replaced.
    fn materialize_resources(&self, doc: &mut Document) -> CoreResult<()> {
        let mut sources = HashMap::new();
        for &id in &self.resource_branches {
            let resource = doc
                .get_dictionary_mut(id)
                .map_err(invalid_pdf)?
                .remove(b"Resources")
                .expect("resource branch was verified");
            let resource_id = match resource {
                Object::Reference(id) => id,
                direct => doc.add_object(direct),
            };
            sources.insert(id, resource_id);
        }
        for &(page, source) in &self.inherited_resources {
            doc.get_dictionary_mut(page)
                .map_err(invalid_pdf)?
                .set("Resources", sources[&source]);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Page(usize),
    Shared,
}

/// Follow object references from the trailer. Each object has at most one exclusive page
/// owner; a second owner or a reference outside replaceable page keys makes it shared.
/// The queue revisits a node only when its owner changes to shared.
fn exclusive_stream_bytes(doc: &Document, pages: &[ObjectId]) -> Vec<usize> {
    let pages_by_id: HashMap<_, _> = pages
        .iter()
        .enumerate()
        .map(|(index, &id)| (id, index))
        .collect();
    let mut owners = HashMap::new();
    let mut pending: VecDeque<_> = doc
        .trailer
        .iter()
        .map(|(_, value)| (Owner::Shared, value))
        .collect();
    while let Some((owner, object)) = pending.pop_front() {
        match object {
            Object::Reference(id) => {
                use std::collections::hash_map::Entry;
                let owner = match owners.entry(*id) {
                    Entry::Vacant(entry) => *entry.insert(owner),
                    Entry::Occupied(mut entry) => {
                        if *entry.get() == owner || *entry.get() == Owner::Shared {
                            continue;
                        }
                        entry.insert(Owner::Shared);
                        Owner::Shared
                    }
                };
                let Some(object) = doc.objects.get(id) else {
                    continue;
                };
                if let (Some(&page), Object::Dictionary(dict)) = (pages_by_id.get(id), object) {
                    pending.extend(dict.iter().map(|(key, value)| {
                        let owner = match key.as_slice() {
                            b"Contents" | b"Resources" => Owner::Page(page),
                            _ => Owner::Shared,
                        };
                        (owner, value)
                    }));
                } else {
                    pending.push_back((owner, object));
                }
            }
            Object::Array(items) => pending.extend(items.iter().map(|item| (owner, item))),
            Object::Dictionary(dict) => {
                pending.extend(dict.iter().map(|(_, value)| (owner, value)));
            }
            Object::Stream(stream) => {
                pending.extend(stream.dict.iter().map(|(_, value)| (owner, value)));
            }
            _ => {}
        }
    }
    let mut sizes: Vec<usize> = vec![0; pages.len()];
    for (id, owner) in owners {
        if let (Owner::Page(page), Some(Object::Stream(stream))) = (owner, doc.objects.get(&id)) {
            sizes[page] = sizes[page].saturating_add(stream.content.len());
        }
    }
    sizes
}

fn replace_page(doc: &mut Document, page: ObjectId, raster: &RasterImage) -> CoreResult<()> {
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => i64::from(raster.width),
            "Height" => i64::from(raster.height),
            "ColorSpace" => if raster.grayscale { "DeviceGray" } else { "DeviceRGB" },
            "BitsPerComponent" => 8,
            "Filter" => "DCTDecode",
        },
        raster.jpeg.clone(),
    ));
    let [a, b, c, d, e, f] = raster.matrix;
    let content = format!("q\n{a} {b} {c} {d} {e} {f} cm\n/Raster Do\nQ");
    let content = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
    let page = doc.get_dictionary_mut(page).map_err(invalid_pdf)?;
    page.set("Contents", content);
    page.set(
        "Resources",
        dictionary! { "XObject" => dictionary! { "Raster" => image } },
    );
    Ok(())
}

fn clear_tags(doc: &mut Document) -> CoreResult<()> {
    let catalog = doc.catalog_mut().map_err(invalid_pdf)?;
    catalog.remove(b"StructTreeRoot");
    catalog.remove(b"MarkInfo");
    doc.traverse_objects(|object| {
        let dict = match object {
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &mut stream.dict,
            _ => return,
        };
        dict.remove(b"StructParents");
        dict.remove(b"StructParent");
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        doc: Document,
        pages: [ObjectId; 3],
        contents: [ObjectId; 3],
        shared: ObjectId,
    }

    fn fixture() -> Fixture {
        let mut doc = Document::with_version("1.4");
        let tree = doc.new_object_id();
        let font = doc.add_object(Stream::new(dictionary! {}, vec![b'f'; 48 * 1024]));
        let shared = doc.add_object(dictionary! { "XObject" => dictionary! { "Shared" => font } });

        let contents = [40, 60, 30]
            .map(|kib| doc.add_object(Stream::new(dictionary! {}, vec![b' '; kib * 1024])));
        let pages = contents.map(|content| {
            doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => tree,
                "Contents" => content,
            })
        });
        doc.objects.insert(
            tree,
            dictionary! {
                "Type" => "Pages",
                "Kids" => pages.map(Object::Reference).to_vec(),
                "Count" => 3,
                "MediaBox" => vec![0.into(), 0.into(), 200.into(), 300.into()],
                "CropBox" => vec![10.into(), 20.into(), 180.into(), 280.into()],
                "Rotate" => 90,
                "Resources" => shared,
            }
            .into(),
        );
        let root = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => tree,
            "Dests" => dictionary! { "Start" => vec![pages[1].into(), "Fit".into()] },
        });
        doc.trailer.set("Root", root);
        Fixture {
            doc,
            pages,
            contents,
            shared,
        }
    }

    fn serialize(doc: &mut Document) -> Vec<u8> {
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    fn raster() -> RasterImage {
        RasterImage {
            grayscale: false,
            jpeg: vec![0xff, 0xd8, 0xff, 0xd9],
            width: 5,
            height: 4,
            matrix: [0.0, 260.0, -170.0, 0.0, 180.0, 20.0],
        }
    }

    #[test]
    fn ranks_by_exclusive_encoded_bytes_and_excludes_annotations() {
        let mut f = fixture();
        let link = f
            .doc
            .add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link" });
        let annots = f.doc.add_object(vec![Object::Reference(link)]);
        f.doc
            .get_dictionary_mut(f.pages[1])
            .unwrap()
            .set("Annots", annots);
        let unreadable = f.doc.add_object(Object::Integer(42));
        f.doc
            .get_dictionary_mut(f.pages[2])
            .unwrap()
            .set("Annots", unreadable);
        let plan = RasterPlan::new(&serialize(&mut f.doc), None).unwrap();
        assert_eq!(plan.pages(), [0]);
        assert!(plan.build(&[(1, &raster())]).is_err());
        assert!(plan.build(&[(2, &raster())]).is_err());
    }

    #[test]
    fn shared_dependencies_do_not_inflate_page_rankings() {
        let mut f = fixture();
        let content = f
            .doc
            .add_object(vec![f.contents[0].into(), f.contents[1].into()]);
        f.doc
            .get_dictionary_mut(f.pages[0])
            .unwrap()
            .set("Contents", content);
        let plan = RasterPlan::new(&serialize(&mut f.doc), None).unwrap();
        assert_eq!(plan.pages(), [0, 2]);
    }

    #[test]
    fn replacement_preserves_identity_destinations_geometry_and_shared_resources() {
        let mut f = fixture();
        let plan = RasterPlan::new(&serialize(&mut f.doc), None).unwrap();
        assert_eq!(plan.pages(), [1, 0, 2]);
        let image = raster();
        let one = Document::load_mem(&plan.build(&[(1, &image)]).unwrap()).unwrap();
        assert_eq!(one.page_iter().collect::<Vec<_>>(), f.pages);
        let original_root = f.doc.catalog().unwrap();
        assert_eq!(
            one.catalog().unwrap().get(b"Dests").unwrap(),
            original_root.get(b"Dests").unwrap()
        );
        let page = one.get_dictionary(f.pages[1]).unwrap();
        let parent = page.get(b"Parent").unwrap().as_reference().unwrap();
        for key in [b"MediaBox".as_slice(), b"CropBox", b"Rotate"] {
            assert_eq!(
                one.get_dictionary(parent).unwrap().get(key).unwrap(),
                f.doc.get_dictionary(parent).unwrap().get(key).unwrap()
            );
        }
        assert!(one.has_object(f.shared));
        assert!(one.has_object(f.contents[0]));
        assert!(!one.has_object(f.contents[1]));
        assert!(one.has_object(f.contents[2]));
        assert_eq!(
            one.get_page_content(f.pages[1]),
            b"q\n0 260 -170 0 180 20 cm\n/Raster Do\nQ\n"
        );
        let resources = page.get(b"Resources").unwrap().as_dict().unwrap();
        let xobjects = resources.get(b"XObject").unwrap().as_dict().unwrap();
        let stream = one
            .get_object(xobjects.get(b"Raster").unwrap().as_reference().unwrap())
            .unwrap()
            .as_stream()
            .unwrap();
        assert_eq!(
            stream.dict.get(b"Filter").unwrap().as_name().unwrap(),
            b"DCTDecode"
        );
        assert_eq!(stream.dict.get(b"Width").unwrap().as_i64().unwrap(), 5);
        assert_eq!(stream.dict.get(b"Height").unwrap().as_i64().unwrap(), 4);
        assert_eq!(stream.content, image.jpeg);
        let all = Document::load_mem(
            &plan
                .build(&[(0, &image), (1, &image), (2, &image)])
                .unwrap(),
        )
        .unwrap();
        assert!(!all.has_object(f.shared));
    }

    #[test]
    fn refuses_signature_fields_layers_and_attached_files() {
        for feature in [
            dictionary! { "AcroForm" => dictionary! { "Fields" => vec![dictionary! { "FT" => "Sig" }.into()] } },
            dictionary! { "AcroForm" => dictionary! { "Fields" => vec![Object::Integer(4)] } },
            dictionary! { "Perms" => dictionary! { "DocMDP" => dictionary! { "Type" => "Sig" } } },
            dictionary! { "OCProperties" => dictionary! { "OCGs" => Vec::<Object>::new() } },
            dictionary! { "Names" => dictionary! { "EmbeddedFiles" => dictionary! {} } },
            dictionary! { "AF" => vec![dictionary! { "Type" => "Filespec" }.into()] },
        ] {
            let mut f = fixture();
            for (key, value) in feature.iter() {
                f.doc.catalog_mut().unwrap().set(key.clone(), value.clone());
            }
            assert!(
                matches!(
                    RasterPlan::new(&serialize(&mut f.doc), None),
                    Err(crate::error::CoreError::InvalidRequest(_))
                ),
                "{feature:?}"
            );
        }
    }

    #[test]
    fn removes_structure_parent_references_from_unmodified_pages_and_annotations() {
        let mut f = fixture();
        let tree = f.doc.add_object(dictionary! { "Type" => "StructTreeRoot" });
        f.doc.catalog_mut().unwrap().set("StructTreeRoot", tree);
        f.doc
            .catalog_mut()
            .unwrap()
            .set("MarkInfo", dictionary! { "Marked" => true });
        let annot = f
            .doc
            .add_object(dictionary! { "Subtype" => "Link", "StructParent" => 1 });
        let page = f.doc.get_dictionary_mut(f.pages[0]).unwrap();
        page.set("Annots", vec![Object::Reference(annot)]);
        page.set("StructParents", 2);
        let plan = RasterPlan::new(&serialize(&mut f.doc), None).unwrap();
        assert!(plan.tagged());
        let out = Document::load_mem(&plan.build(&[(1, &raster())]).unwrap()).unwrap();
        assert!(!out.catalog().unwrap().has(b"StructTreeRoot"));
        assert!(!out.catalog().unwrap().has(b"MarkInfo"));
        assert!(!out.has_object(tree));
        assert!(!out
            .get_dictionary(f.pages[0])
            .unwrap()
            .has(b"StructParents"));
        assert!(!out.get_dictionary(annot).unwrap().has(b"StructParent"));
        assert!(out.has_object(f.contents[0]));
    }
}
