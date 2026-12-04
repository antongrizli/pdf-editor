# PDF Editor

A macOS (Apple Silicon) PDF editor built with Tauri 2 and Rust. Licensed under PolyForm Strict 1.0.0 (see `LICENSE`).

## Download

Get the `.dmg` from [Releases](https://github.com/antongrizli/pdf-editor/releases) (Apple Silicon, macOS 14 or later).
**nightly** is the latest build of `main`; versioned releases are the stable ones. The app is not notarized: after
dragging it to Applications, run `xattr -dr com.apple.quarantine "/Applications/PDF Editor.app"`.

## Prerequisites

- Rust (installed via rustup; `rust-toolchain.toml` pins the toolchain to 1.99.1)
- Node 24 (CI's version; the test tools need 22.22.2 or later)
- `brew install qpdf` (used to build test fixtures)

## Setup

```bash
bash scripts/fetch-pdfium.sh
```

This downloads and verifies PDFium into `vendor/pdfium/lib/`. Tools find it through
`PDFIUM_LIB_DIR` (default: `<repo>/vendor/pdfium/lib`).

## Bundled fonts

The app carries open fonts so text edits do not fall back to a different-looking font when a popular one is missing:
Noto (the general fallback) and metric-compatible stand-ins for Calibri (Carlito), Cambria (Caladea), Arial, Times New
Roman and Courier New (Liberation) and Segoe UI (Selawik). They are committed under `crates/fonts/assets/`; to
reproduce them from the pinned upstream sources run `bash scripts/fetch-fonts.sh` (Noto: `scripts/fetch-noto.sh`).
Calibri, Cambria and the other Microsoft fonts themselves are proprietary and are never bundled.

## Build the UI first

`tauri::generate_context!` embeds `ui/dist` (git-ignored), so on a fresh clone build the UI before
running any cargo command (same order as CI):

```bash
cd ui && npm ci && npm run build && cd ..
```

## Test

```bash
cargo test --workspace
```

## Run

```bash
cd ui && npm i && npm run tauri dev
```

`npm run tauri` runs the Tauri CLI from the repo root (`cd .. && tauri`) so it finds `src-tauri/`; the CLI must not be run from `ui/` directly. Frontend checks: `cd ui && npm test && npm run lint`.

## Build disk usage

Development builds keep line numbers for workspace backtraces, omit dependency debug symbols
and do not keep incremental compilation data. Cargo never removes old artifacts and has no
size limit, so run this from time to time, with the app and dev server stopped:

```bash
bash scripts/clean-build.sh
```

It runs `cargo clean` only when `target/` is over 10 GB (pass another number of GB to change
that). The next build recompiles everything.

## Editing OCR and signing

- **File → Close document** returns to the empty window. If the PDF has unsaved changes, the app
  asks before discarding them.

- In Editing mode, click supported invisible OCR text to edit it. Undo restores the original.
- Open the signature icon in the Edit toolbar to choose a saved signature or add a new one.
  Draw, type, or import a signature image, then place it on the page. Select a placed signature
  during the session to move, resize, or delete it.
- In **File → Sign with certificate**, choose a PKCS #12 identity (`.p12` or `.pfx`) and save a
  signed copy. The copy includes current edits and opens in Viewing. **File → Signatures** reports
  the integrity of signatures and whether later changes exist. Certificate trust is unchecked, so a
  self-signed or unknown certificate still reads as valid here and shows as unverified in Acrobat. A signed file
  cannot be signed a second time, and a placed signature can be moved or deleted only in the session that placed it.

### Reconstructing patterned scan backgrounds on macOS

LaMa is an optional download under **Settings → Scanned Text → Background Reconstruction**.
Settings shows live download progress. The app verifies the pinned model and compiles it with
Core ML. You can turn off automatic reconstruction while keeping the model installed, or
remove it to reclaim about 207 MiB. Apple Vision OCR is available before
installation. When editing a line on an uneven background, the editor previews the reconstructed
area before applying the edit. Inference runs locally and the scan stays in memory.

For the Core ML integration test, prepare the development assets with
`bash scripts/fetch-inpainting.sh` and run
`cargo test -p pdf-core --test scan_edit core_ml_reconstructs -- --ignored`.

## Images and shapes

- **Insert image** in the Edit toolbar takes a PNG or JPEG (up to 25 MB and 40 megapixels). Click the page to place it a third
  of the page wide, or drag to set its width. The move and resize handles appear as soon as the image is placed. In Editing mode,
  click an added image to select it again. Hold Shift to resize without keeping the proportions.
- **Select annotations** also shows existing images and vector paths. Move, resize, replace, or delete an
  editable image. Move or delete an editable path. Select a locked item to see why it cannot be edited.
  This includes clipped objects, inline images, and drawings inside a Form XObject.

- In the Edit toolbar, choose **Line**, **Arrow**, **Rectangle**, or **Ellipse**, then drag on the page.
  Hold Shift to snap lines and arrows to 45° increments or draw a square or circle. Set the stroke colour
  and width in the toolbar. Rectangles and ellipses also support a fill colour.
- Shapes are saved as printable PDF annotations. Use the handles after drawing or choose **Select annotations**
  to move, resize, restyle, or delete a shape after reopening the PDF. Drag either endpoint of a line or
  arrow to change its direction.

## Scanned PDFs

- **Edit → Make searchable…** starts OCR immediately for the current page if it is eligible.
  The panel also offers all eligible pages. Apple Vision detects the language automatically and
  runs locally. Its first request
  can take longer than later pages. You can cancel while recognition is running.
- Editing mode offers a dismissible shortcut when the current page is eligible. It opens the
  recognition settings so you can choose when to start.
- The added text is invisible and supports search, selection, and copy after saving.
  Existing text layers are skipped. One Undo removes the layer added by the batch.
- Entering Editing mode on a raw scan starts recognition for the current page. **Edit scanned
  text…** starts recognition on demand. Select a line to correct or clear it. The preview shows the sampled
  paper colour. **Done** applies one undoable correction and keeps the replacement searchable.
  Clicking text made searchable in the editor also starts scan recognition. Read-only lines
  show why the editor cannot safely replace them.

## Markdown and Word conversion

- Choose **File → Convert document…** and select all pages, the current page, or pages selected
  in the sidebar. **Export DOCX…** saves an editable Word document from those pages.
- **Edit Markdown** opens a draft you can edit or save as a Markdown file. For image-only scanned
  pages, it recognizes text locally and can recover simple ruled tables, including empty rows.
  The source PDF stays unchanged. Keep its companion
  image folder next to the Markdown file if one is created.
- From the Markdown draft, **Create PDF** opens a new unsaved PDF. **Replace pages…** applies the
  rebuilt layout to the source as one undoable edit. Conversion estimates reading order and
  rebuilds the layout. Annotations and form fields on replaced pages are removed.
- PDF rebuilds reuse images extracted from the selected pages. An external image reference
  contributes its alt text. If a character is outside the bundled fonts' coverage, you can
  still save the Markdown draft.

## Marking up text

- In **Edit → Annotate**, choose Highlight, Underline or Strike out and drag over text. Each mark is one undoable
  edit saved as a standard PDF annotation with its own appearance, so Preview and Acrobat draw it the same way.
  **Select annotations** lists a page's existing annotations (not links or form fields); choose one and press Delete
  to remove it with its popup and replies.
- The Edit toolbar also has icons for **Add note**, **Add free text**, and **Draw**. Click a note marker to
  read it. In Editing mode, drag the marker to move a note made in this app, or choose **Edit text** to update it. Choose **Select annotations**
  for the rest of the annotation controls.
- **Forms:** a PDF with form fields shows "This form has N fields" with a **Fill form** button (Editing mode). Text,
  checkbox, radio, dropdown and list fields can be filled; Tab follows the page's order; **Highlight fields** shades them. Values
  and appearances are written into the file so other readers show them the same way. Scripts and XFA recalculation are not run;
  signature fields and push buttons are left alone.

## Third-party notices

`THIRD_PARTY_NOTICES.md` is generated (Rust crates via cargo-about, npm production deps via
license-checker-rseidelsohn, PDFium licenses from the pdfium-binaries archive). Regenerate and commit it
whenever Rust or npm dependencies (or the PDFium version) change:

```bash
brew install cargo-about   # once
bash scripts/gen-notices.sh
```

`about.toml` and `deny.toml` share the same license allowlist; keep them in sync.

## CI

`.github/workflows/ci.yml` (macos-26, Apple Silicon) builds the UI first (`tauri::generate_context!` needs `ui/dist`),
then fetches PDFium, runs clippy, tests, `cargo deny check licenses` (cargo-deny installed via
`taiki-e/install-action`), and builds the `.app` bundle and `.dmg`. It runs on pushes, pull requests and manual dispatch.

The run's `PDF-Editor-macos-arm64.zip` artifact holds the app. It is signed ad hoc and not notarized, so macOS
blocks a downloaded copy; after unzipping, run `xattr -dr com.apple.quarantine "PDF Editor.app"`.

## Releases

After all CI checks pass, a push to `main` replaces the **nightly** pre-release (unless only `*.md` files changed since
it), and a tag creates a stable release whose app version comes from the tag:

```bash
git tag v0.2.0 && git push origin v0.2.0
```

