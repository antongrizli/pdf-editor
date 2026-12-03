use super::{build_line, normalized_quad, validate_image_size, OcrError};

#[test]
fn converts_utf16_ranges_after_emoji_and_combining_mark() {
    let text = "🙂 e\u{301},  Nº 0417!";
    let quad = normalized_quad([[0.0, 1.0]; 4]).unwrap();
    let mut ranges = Vec::new();
    let line = build_line(text.into(), 0.8, quad, |range| {
        ranges.push(range);
        Some(quad)
    });
    assert_eq!(ranges, [0..2, 3..6, 8..10, 11..16]);
    assert_eq!(line.text, text);
    let words: Vec<_> = line
        .words
        .iter()
        .map(|word| &line.text[word.byte_range.clone()])
        .collect();
    assert_eq!(words, ["🙂", "e\u{301},", "Nº", "0417!"]);
}

#[test]
fn absent_word_box_preserves_line_text_and_geometry() {
    let quad = normalized_quad([[0.25, 0.75]; 4]).unwrap();
    let line = build_line("Счёт № 0417".into(), 0.8, quad, |range| {
        (range != (5..6)).then_some(quad)
    });
    assert_eq!(line.text, "Счёт № 0417");
    assert_eq!(line.quad, quad);
    assert!(line.words.is_empty());
}

#[test]
fn converts_each_corner_to_top_left_coordinates() {
    let quad =
        normalized_quad([[0.125, 0.75], [0.75, 0.875], [0.25, 0.25], [0.875, 0.375]]).unwrap();
    assert_eq!(quad.top_left, [0.125, 0.25]);
    assert_eq!(quad.top_right, [0.75, 0.125]);
    assert_eq!(quad.bottom_left, [0.25, 0.75]);
    assert_eq!(quad.bottom_right, [0.875, 0.625]);
    assert!(normalized_quad([[0.0, f64::NAN]; 4]).is_none());
    assert!(normalized_quad([[f64::INFINITY, 0.0]; 4]).is_none());
}

#[test]
fn validates_pixel_and_side_limits() {
    assert!(validate_image_size(2550, 3300).is_ok());
    assert!(validate_image_size(2480, 3508).is_ok());
    assert!(validate_image_size(2500, 4000).is_ok());
    for (width, height) in [(0, 10), (8193, 1), (2500, 4001), (u32::MAX, u32::MAX)] {
        assert!(matches!(
            validate_image_size(width, height),
            Err(OcrError::InvalidImageSize { .. })
        ));
    }
}
