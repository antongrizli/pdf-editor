use compress::{fixtures, placement_sizes, placement_unparsed, placement_unparsed_with_budget};

fn near(a: (f32, f32), b: (f32, f32)) {
    assert!(
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01,
        "{a:?} != {b:?}"
    );
}

#[test]
fn shared_image_takes_largest_placement() {
    let (sizes, _) = placement_sizes(&fixtures::shared_image_pdf());
    assert_eq!(sizes.len(), 1);
    near(sizes[0], (4.0, 4.0));
}

#[test]
fn form_scale_is_applied() {
    let (sizes, _) = placement_sizes(&fixtures::form_image_pdf());
    assert_eq!(sizes.len(), 1);
    near(sizes[0], (1.0, 1.0));
}

#[test]
fn rotation_swaps_axes_correctly() {
    let (sizes, _) = placement_sizes(&fixtures::rotated_image_pdf());
    assert_eq!(sizes.len(), 1);
    near(sizes[0], (3.0, 2.0));
}

#[test]
fn inline_images_are_counted() {
    let (sizes, inline) = placement_sizes(&fixtures::inline_image_pdf());
    assert_eq!(inline, 1);
    assert_eq!(sizes.len(), 1);
    near(sizes[0], (1.0, 1.0));
}

#[test]
fn cyclic_form_terminates() {
    let (sizes, _) = placement_sizes(&fixtures::cyclic_form_pdf());
    assert_eq!(sizes.len(), 1);
    near(sizes[0], (2.0, 2.0));
}

#[test]
fn unplaced_image_has_no_size() {
    let (sizes, _) = placement_sizes(&fixtures::image_page_pdf("0 0 m 10 10 l S\n"));
    assert!(sizes.is_empty());
}

#[test]
fn unbalanced_q_is_ignored_and_cm_accumulates() {
    let pdf = fixtures::image_page_pdf("Q Q q 2 0 0 2 0 0 cm 72 0 0 72 0 0 cm /Im0 Do Q Q\n");
    let (sizes, _) = placement_sizes(&pdf);
    near(sizes[0], (2.0, 2.0));
}

#[test]
fn degenerate_sizes_are_ignored() {
    let pdf = fixtures::image_page_pdf("q 0 0 0 0 0 0 cm /Im0 Do Q q 72 0 0 0 0 0 cm /Im0 Do Q\n");
    assert!(placement_sizes(&pdf).0.is_empty());
}

#[test]
fn damaged_content_is_unparsed_and_its_images_have_no_size() {
    // The first Do is well formed; the garbage after it would make a lenient
    // decoder stop silently. The whole stream must be unparsed.
    let pdf = fixtures::image_page_pdf("q 72 0 0 72 0 0 cm /Im0 Do Q\n) ] > > <<<\n");
    let (sizes, _) = placement_sizes(&pdf);
    assert!(sizes.is_empty(), "{sizes:?}");
    assert_eq!(placement_unparsed(&pdf), 1);
}

#[test]
fn indirect_decode_parms_is_unparsed() {
    let pdf = fixtures::indirect_parms_content_pdf();
    assert!(placement_sizes(&pdf).0.is_empty());
    assert_eq!(placement_unparsed(&pdf), 1);
}

#[test]
fn image_in_an_unparsed_page_is_not_sized_by_another_page() {
    // Page 1 draws the image small and parses; page 2 (damaged) might draw it huge.
    // Sharing the image across both must leave it unsized.
    let pdf = fixtures::shared_image_two_page_damaged_pdf();
    assert!(placement_sizes(&pdf).0.is_empty());
}

#[test]
fn form_bomb_is_bounded() {
    let pdf = fixtures::form_bomb_pdf(8, 12);
    let (sizes, _) = placement_sizes(&pdf);
    assert!(sizes.is_empty(), "aborted walk claims no placements");
    assert!(placement_unparsed(&pdf) >= 1);
}

#[test]
fn image_in_annotation_appearance_is_not_sized() {
    // 1 in on the page, 6 in in an /AP stream the walker does not interpret.
    let (sizes, _) = placement_sizes(&fixtures::annotation_appearance_pdf());
    assert!(sizes.is_empty(), "{sizes:?}");
}

#[test]
fn content_beyond_the_decode_cap_is_poisoned() {
    // 33 MiB of `q\n` (over the 32 MiB cap) deflates to a tiny stream.
    let pdf = fixtures::repeated_content_pdf(b"q\n", 17_300_000);
    assert!(placement_sizes(&pdf).0.is_empty());
    assert_eq!(placement_unparsed(&pdf), 1);
}

#[test]
fn too_many_operations_are_poisoned() {
    let pdf = fixtures::repeated_content_pdf(b"q\n", 4_500_000);
    assert!(placement_sizes(&pdf).0.is_empty());
    assert_eq!(placement_unparsed(&pdf), 1);
}

#[test]
fn user_unit_scales_the_size() {
    let (sizes, _) = placement_sizes(&fixtures::user_unit_pdf(2.into()));
    near(sizes[0], (2.0, 2.0));
}

#[test]
fn malformed_user_unit_is_unplaced() {
    let (sizes, _) = placement_sizes(&fixtures::user_unit_pdf(lopdf::Object::Name(b"x".to_vec())));
    assert!(sizes.is_empty());
}

#[test]
fn malformed_form_matrix_is_unplaced() {
    let (sizes, _) = placement_sizes(&fixtures::form_bad_matrix_pdf());
    assert!(sizes.is_empty());
}

#[test]
fn depth_skipped_form_poisons_its_images() {
    let (sizes, _) = placement_sizes(&fixtures::form_chain_pdf(20));
    assert!(sizes.is_empty(), "{sizes:?}");
}

#[test]
fn shallow_form_chain_still_places() {
    let (sizes, _) = placement_sizes(&fixtures::form_chain_pdf(3));
    near(sizes[0], (2.0, 2.0));
}

#[test]
fn tiling_pattern_poisons_its_images() {
    let (sizes, _) = placement_sizes(&fixtures::pattern_pdf());
    assert!(sizes.is_empty(), "{sizes:?}");
}

#[test]
fn type3_font_with_resources_poisons_its_images() {
    let (sizes, _) = placement_sizes(&fixtures::type3_pdf(true));
    assert!(sizes.is_empty(), "{sizes:?}");
}

#[test]
fn type3_font_without_resources_poisons_page_resources() {
    let (sizes, _) = placement_sizes(&fixtures::type3_pdf(false));
    assert!(sizes.is_empty(), "{sizes:?}");
}

#[test]
fn smask_group_form_poisons_its_images_even_when_also_drawn() {
    let (sizes, _) = placement_sizes(&fixtures::smask_form_pdf());
    assert!(sizes.is_empty(), "{sizes:?}");
}

#[test]
fn delimiter_separated_tokens_are_bounded() {
    // 16 MiB of `[]TJ` has no whitespace at all.
    let pdf = fixtures::repeated_content_pdf(b"[]TJ", 4_000_000);
    assert!(placement_sizes(&pdf).0.is_empty());
    assert_eq!(placement_unparsed(&pdf), 1);
    let pdf = fixtures::repeated_content_pdf(b"()'", 5_592_405);
    assert!(placement_sizes(&pdf).0.is_empty());
    assert_eq!(placement_unparsed(&pdf), 1);
}

#[test]
fn large_realistic_content_still_parses() {
    let unit = b"0.5 0 0 RG 10 10 m 20 20 l S\n";
    let pdf = fixtures::repeated_content_pdf(unit, 36_000); // ~1 MiB
    let (sizes, _) = placement_sizes(&pdf);
    near(sizes[0], (1.0, 1.0));
    assert_eq!(placement_unparsed(&pdf), 0);
}

#[test]
fn page_ops_are_released_after_each_page() {
    // Four pages of ~11k ops each under a 40k budget: retained together they would
    // exceed it, so later pages would be unparsed.
    let pdf = fixtures::many_big_pages_pdf(4, b"q\n", 11_000);
    assert_eq!(placement_unparsed_with_budget(&pdf, 40_000), 0);
    // Sanity: a budget below one page's estimate leaves every page unparsed.
    assert_eq!(placement_unparsed_with_budget(&pdf, 5_000), 4);
}

#[test]
fn indirect_smask_and_group_poison_their_images() {
    let (sizes, _) = placement_sizes(&fixtures::smask_indirect_pdf());
    assert!(sizes.is_empty(), "{sizes:?}");
}
