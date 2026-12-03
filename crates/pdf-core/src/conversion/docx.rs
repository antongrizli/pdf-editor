//! The small, write-only WordprocessingML subset used by conversion. This uses ZIP directly
//! because the current docx-rs release depends on a ZIP version with unresolved advisories.

use std::fmt::Write as _;
use std::io::{Cursor, Write};

use super::{asset_name, Block, Document, Image};
use crate::{Align, CoreError, CoreResult, ParaKind, Paragraph};

const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006";
const DOCX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

pub(super) fn package(document: &Document) -> CoreResult<Vec<u8>> {
    let mut xml = format!(
        r#"{XML}<w:document xmlns:w="{WORD}" xmlns:r="{OFFICE}" xmlns:wp="{DRAWING}/wordprocessingDrawing" xmlns:a="{DRAWING}/main" xmlns:pic="{DRAWING}/picture"><w:body>"#
    );
    let mut styles = format!(r#"{XML}<w:styles xmlns:w="{WORD}">"#);
    for level in 1..=6 {
        write!(styles, r#"<w:style w:type="paragraph" w:styleId="Heading{level}"><w:name w:val="heading {level}"/><w:pPr><w:keepNext/><w:outlineLvl w:val="{}"/></w:pPr></w:style>"#, level - 1).unwrap();
    }
    styles.push_str("</w:styles>");
    let mut lists = format!(r#"{XML}<w:numbering xmlns:w="{WORD}">"#);
    for (id, kind, label) in [(0, "bullet", "•"), (1, "decimal", "%1.")] {
        write!(lists, r#"<w:abstractNum w:abstractNumId="{id}"><w:multiLevelType w:val="singleLevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="{kind}"/><w:lvlText w:val="{label}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum>"#).unwrap();
    }
    lists.push_str(r#"<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#);
    let mut next_id = 2;
    let mut ordered = None;
    for block in &document.blocks {
        match block {
            Block::Paragraphs(paragraphs) => {
                for paragraph in paragraphs {
                    let number_id = match paragraph.kind {
                        ParaKind::Ordered { number } => {
                            let id = if let Some((id, _)) =
                                ordered.filter(|&(_, expected)| expected == number)
                            {
                                id
                            } else {
                                let id = next_id;
                                next_id += 1;
                                write!(lists, r#"<w:num w:numId="{id}"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="{number}"/></w:lvlOverride></w:num>"#).unwrap();
                                id
                            };
                            ordered = Some((id, number + 1));
                            Some(id)
                        }
                        ParaKind::Bullet => {
                            ordered = None;
                            Some(1)
                        }
                        _ => {
                            ordered = None;
                            None
                        }
                    };
                    write_paragraph(&mut xml, paragraph, number_id);
                }
            }
            Block::Table(rows) => {
                ordered = None;
                xml.push_str(r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/><w:tblBorders>"#);
                for edge in ["top", "left", "bottom", "right", "insideH", "insideV"] {
                    write!(xml, r#"<w:{edge} w:val="single" w:sz="4"/>"#).unwrap();
                }
                xml.push_str("</w:tblBorders></w:tblPr><w:tblGrid>");
                if let Some(row) = rows.first() {
                    for _ in row {
                        write!(xml, r#"<w:gridCol w:w="{}"/>"#, 9000 / row.len()).unwrap();
                    }
                }
                xml.push_str("</w:tblGrid>");
                for (index, row) in rows.iter().enumerate() {
                    xml.push_str("<w:tr>");
                    if index == 0 {
                        xml.push_str("<w:trPr><w:tblHeader/></w:trPr>");
                    }
                    for cell in row {
                        xml.push_str("<w:tc>");
                        if cell.is_empty() {
                            xml.push_str("<w:p/>");
                        } else {
                            for paragraph in cell {
                                write_paragraph(&mut xml, paragraph, None);
                            }
                        }
                        xml.push_str("</w:tc>");
                    }
                    xml.push_str("</w:tr>");
                }
                xml.push_str("</w:tbl>");
            }
            Block::Image(index) => {
                ordered = None;
                write_image(&mut xml, index + 1, &document.images.entries[*index]);
            }
        }
    }
    xml.push_str("</w:body></w:document>");
    lists.push_str("</w:numbering>");

    let mut document_rels = format!(
        r#"{XML}<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="styles" Type="{OFFICE}/styles" Target="styles.xml"/><Relationship Id="numbering" Type="{OFFICE}/numbering" Target="numbering.xml"/>"#
    );
    for index in 0..document.images.entries.len() {
        write!(
            document_rels,
            r#"<Relationship Id="image{}" Type="{OFFICE}/image" Target="media/{}"/>"#,
            index + 1,
            asset_name(index)
        )
        .unwrap();
    }
    document_rels.push_str("</Relationships>");

    let content_types = format!(
        r#"{XML}<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{DOCX_MIME}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="{DOCX_MIME}.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="{DOCX_MIME}.numbering+xml"/></Types>"#
    );
    let relationships = format!(
        r#"{XML}<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="document" Type="{OFFICE}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let error = |err: zip::result::ZipError| {
        CoreError::Io(format!("Could not build the Word document: {err}"))
    };
    let mut add = |name: &str, bytes: &[u8]| -> CoreResult<()> {
        zip.start_file(name, options).map_err(error)?;
        zip.write_all(bytes).map_err(|err| error(err.into()))
    };
    for (name, part) in [
        ("[Content_Types].xml", content_types),
        ("_rels/.rels", relationships),
        ("word/document.xml", xml),
        ("word/styles.xml", styles),
        ("word/numbering.xml", lists),
        ("word/_rels/document.xml.rels", document_rels),
    ] {
        add(name, part.as_bytes())?;
    }
    for (index, image) in document.images.entries.iter().enumerate() {
        add(&format!("word/media/{}", asset_name(index)), &image.png)?;
    }
    Ok(zip.finish().map_err(error)?.into_inner())
}

fn write_paragraph(xml: &mut String, paragraph: &Paragraph, number_id: Option<usize>) {
    xml.push_str("<w:p><w:pPr>");
    if let ParaKind::Heading { level } = paragraph.kind {
        write!(xml, r#"<w:pStyle w:val="Heading{level}"/>"#).unwrap();
    }
    if let Some(id) = number_id {
        write!(
            xml,
            r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="{id}"/></w:numPr>"#
        )
        .unwrap();
    }
    let alignment = match paragraph.align {
        Align::Left => "left",
        Align::Center => "center",
        Align::Right => "right",
        Align::Justify => "both",
    };
    write!(xml, r#"<w:jc w:val="{alignment}"/></w:pPr>"#).unwrap();
    for run in &paragraph.runs {
        let style = &run.style;
        xml.push_str(r#"<w:r><w:rPr><w:rFonts w:ascii=""#);
        escape(xml, &style.family);
        xml.push_str(r#"" w:hAnsi=""#);
        escape(xml, &style.family);
        xml.push_str(r#""/>"#);
        if style.bold {
            xml.push_str("<w:b/>");
        }
        if style.italic {
            xml.push_str("<w:i/>");
        }
        if let Some(color) = style
            .color
            .strip_prefix('#')
            .filter(|color| color.len() == 6 && color.bytes().all(|ch| ch.is_ascii_hexdigit()))
        {
            write!(xml, r#"<w:color w:val="{color}"/>"#).unwrap();
        }
        let size = (style.size_pt * 2.0).round().clamp(2.0, 3276.0) as u32;
        write!(xml, r#"<w:sz w:val="{size}"/>"#).unwrap();
        if style.underline {
            xml.push_str(r#"<w:u w:val="single"/>"#);
        }
        xml.push_str(r#"</w:rPr><w:t xml:space="preserve">"#);
        escape(xml, &run.text);
        xml.push_str("</w:t></w:r>");
    }
    xml.push_str("</w:p>");
}

fn escape(xml: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => xml.push_str("&amp;"),
            '<' => xml.push_str("&lt;"),
            '>' => xml.push_str("&gt;"),
            '"' => xml.push_str("&quot;"),
            '\t'
            | '\n'
            | '\r'
            | '\u{20}'..='\u{d7ff}'
            | '\u{e000}'..='\u{fffd}'
            | '\u{10000}'..='\u{10ffff}' => xml.push(ch),
            _ => {}
        }
    }
}

fn write_image(xml: &mut String, id: usize, image: &Image) {
    let aspect = image.pixel_width as f32 / image.pixel_height as f32;
    let width = image.width_pt.min(420.0).min(600.0 * aspect);
    let width_emu = ((width * 12700.0).round() as u32).max(1);
    let height_emu = ((width * 12700.0 / aspect).round() as u32).max(1);
    write!(xml, r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="{width_emu}" cy="{height_emu}"/><wp:docPr id="{id}" name="Image {id}"/><a:graphic><a:graphicData uri="{DRAWING}/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Image {id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="image{id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{width_emu}" cy="{height_emu}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#).unwrap();
}
