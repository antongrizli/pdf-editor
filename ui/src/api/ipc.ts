import { Channel, invoke } from '@tauri-apps/api/core'
import type {
  PageImage, PageObjectInfo, ForeignObjectChange, FieldPatch, FormFieldInfo, FormInfo,
  AnnotationInfo, AnnotationPatch, CertificateAppearance, FreeTextSpec, InkSpec, MarkupSpec, NoteSpec, ShapeSpec, TextSelection,
  Signature,
  SignatureKind,
  SignatureLibrary,
  CompressPreview, CompressProgress, DocId, DocInfo, LayoutPreview, OutlineItem, RectPt,
  OcrAvailability, OcrPageInfo, OcrPreparation, OcrProgress, OcrRecognitionLevel, ScanEligibility, SaveOutcome, ScanEditPreparation, SearchHit, SignatureState, Target, TextBlock, TextEditOutcome, TextTable,
} from './types'

// Thin typed wrappers over the Tauri commands; rejections are CoreError values.

// Native file dialogs run in Rust; only paths they return may be opened or written.
export function chooseOpenPath(): Promise<string | null> {
  return invoke<string | null>('choose_open_path')
}

export function chooseSavePath(defaultPath?: string): Promise<string | null> {
  return invoke<string | null>('choose_save_path', { defaultPath })
}

export type ConversionFormat = 'markdown' | 'docx'

export function chooseConversionPath(format: ConversionFormat, defaultPath: string): Promise<string | null> {
  return invoke('choose_conversion_path', { format, defaultPath })
}

export function prepareMarkdown(doc: DocId, revision: number, pages: number[]): Promise<string> {
  return invoke('prepare_markdown', { doc, revision, pages })
}

export function exportConversion(
  doc: DocId, revision: number, pages: number[], format: ConversionFormat, dest: string, markdown?: string,
): Promise<void> {
  return invoke('export_conversion', { doc, revision, pages, format, dest, ...(markdown !== undefined && { markdown }) })
}

export function rebuildMarkdown(
  doc: DocId, revision: number, pages: number[], markdown: string, replace: boolean,
): Promise<DocInfo> {
  return invoke('rebuild_markdown', { doc, revision, pages, markdown, replace })
}

export function openDocument(path: string, password?: string): Promise<DocInfo> {
  return invoke<DocInfo>('open_document', { path, password })
}

export function closeDocument(doc: DocId): Promise<void> {
  return invoke<void>('close_document', { doc })
}

export function searchDocument(doc: DocId, query: string): Promise<SearchHit[]> {
  return invoke<SearchHit[]>('search_document', { doc, query })
}

export function saveDocument(doc: DocId): Promise<SaveOutcome> {
  return invoke<SaveOutcome>('save_document', { doc })
}

export function saveDocumentAs(doc: DocId, dest: string, allowSignedOverwrite = false): Promise<SaveOutcome> {
  return invoke<SaveOutcome>('save_document_as', { doc, dest, ...(allowSignedOverwrite && { allowSignedOverwrite }) })
}

export function compressPreview(
  doc: DocId,
  target: Target,
  onProgress: (progress: CompressProgress) => void,
  smallerCopy = false,
): Promise<CompressPreview> {
  const channel = new Channel<CompressProgress>()
  channel.onmessage = onProgress
  return invoke<CompressPreview>('compress_preview', {
    doc, target, onProgress: channel, ...(smallerCopy && { smallerCopy }),
  })
}

export function cancelCompress(doc: DocId): Promise<void> {
  return invoke<void>('cancel_compress', { doc })
}

export function closeCompressPreview(doc: DocId): Promise<void> {
  return invoke<void>('close_compress_preview', { doc })
}

export function saveCompressedCopy(doc: DocId, preview: DocId, dest: string): Promise<SaveOutcome> {
  return invoke<SaveOutcome>('save_compressed_copy', { doc, preview, dest })
}

export function documentInfo(doc: DocId): Promise<DocInfo> {
  return invoke<DocInfo>('document_info', { doc })
}

// Page operations, undo and redo resolve to the document's fresh DocInfo.
export function deletePages(doc: DocId, pages: number[]): Promise<DocInfo> {
  return invoke<DocInfo>('delete_pages', { doc, pages })
}

export function movePages(doc: DocId, pages: number[], to: number): Promise<DocInfo> {
  return invoke<DocInfo>('move_pages', { doc, pages, to })
}

export function rotatePages(doc: DocId, pages: number[], quarterTurns: number): Promise<DocInfo> {
  return invoke<DocInfo>('rotate_pages', { doc, pages, quarterTurns })
}

export function insertBlankPage(doc: DocId, at: number, widthPt: number, heightPt: number): Promise<DocInfo> {
  return invoke<DocInfo>('insert_blank_page', { doc, at, widthPt, heightPt })
}

export function insertPagesFromFile(doc: DocId, at: number, source: string, password?: string): Promise<DocInfo> {
  return invoke<DocInfo>('insert_pages_from_file', { doc, at, source, password })
}

/** Resolves to the written path. */
export function extractPages(doc: DocId, pages: number[], dest: string): Promise<string> {
  return invoke<string>('extract_pages', { doc, pages, dest })
}

export function undo(doc: DocId): Promise<DocInfo> {
  return invoke<DocInfo>('undo', { doc })
}

export function redo(doc: DocId): Promise<DocInfo> {
  return invoke<DocInfo>('redo', { doc })
}

export function getOutline(doc: DocId): Promise<OutlineItem[]> {
  return invoke<OutlineItem[]>('get_outline', { doc })
}

/** The signatures of the file the document was read from; see `SignatureState`. */
export function getSignatureState(doc: DocId): Promise<SignatureState> {
  return invoke<SignatureState>('get_signature_state', { doc })
}

const MAX_SIGNATURE_IMAGE_BYTES = 25 * 1024 * 1024

export function chooseCertificatePath(): Promise<string | null> {
  return invoke('choose_certificate_path')
}

export function signWithCertificate(
  doc: DocId, revision: number, certificate: string, password: string, dest: string,
  appearance?: CertificateAppearance,
): Promise<string> {
  return invoke('sign_with_certificate', { doc, revision, certificate, password, dest, appearance: appearance ?? null })
}

export function normalizeSignatureImage(bytes: Uint8Array): Promise<number[]> {
  if (bytes.length > MAX_SIGNATURE_IMAGE_BYTES) {
    return Promise.reject({ kind: 'InvalidRequest', message: 'the image is larger than 25 MB' })
  }
  return invoke('normalize_signature_image', { bytes: Array.from(bytes) })
}

export function listSignatures(): Promise<SignatureLibrary> {
  return invoke<SignatureLibrary>('list_signatures')
}

/** Bytes are PNG or JPEG data; the app normalises them. Sent as a plain byte array. */
export function saveSignature(name: string, kind: SignatureKind, bytes: Uint8Array | number[]): Promise<Signature> {
  // Same limit and wording as the app, checked before the (large) copy into a JSON array.
  if (bytes.length > MAX_SIGNATURE_IMAGE_BYTES) {
    return Promise.reject({ kind: 'InvalidRequest', message: 'the image is larger than 25 MB' })
  }
  return invoke<Signature>('save_signature', { name, kind, bytes: Array.from(bytes) })
}

/**
 * Draws a signature image (PNG bytes) on `page`, filling `rect` (displayed points), as one
 * undoable edit. A stale `revision` is refused with `Stale`. Sent as a plain byte array.
 */
export function placeSignature(doc: DocId, page: number, revision: number, rect: RectPt, png: Uint8Array | number[]): Promise<TextEditOutcome> {
  // Same limit and wording as the app, checked before the (large) copy into a JSON array.
  if (png.length > MAX_SIGNATURE_IMAGE_BYTES) {
    return Promise.reject({ kind: 'InvalidRequest', message: 'the image is larger than 25 MB' })
  }
  return invoke<TextEditOutcome>('place_signature', { doc, page, revision, rect, png: Array.from(png) })
}

/** The text between two displayed points on `page`, and one rectangle per selected line. */
export function selectText(doc: DocId, page: number, from: [number, number], to: [number, number]): Promise<TextSelection> {
  return invoke<TextSelection>('select_text', { doc, page, from, to })
}

const MAX_MARKUP_RECTS = 500

/** Adds a highlight, underline or strikethrough as one undoable edit. */
export function addMarkup(doc: DocId, page: number, revision: number, spec: MarkupSpec): Promise<TextEditOutcome> {
  if (spec.rects.length === 0 || spec.rects.length > MAX_MARKUP_RECTS) {
    return Promise.reject({ kind: 'InvalidRequest', message: 'select between 1 and 500 lines of text to mark' })
  }
  return invoke<TextEditOutcome>('add_markup', { doc, page, revision, spec })
}

const MAX_CONTENTS_CHARS = 10_000
const MAX_STROKES = 64
const MAX_POINTS_PER_STROKE = 5_000
const MAX_POINTS_TOTAL = 50_000

function refuse(message: string): Promise<never> {
  return Promise.reject({ kind: 'InvalidRequest', message })
}

/** Adds a sticky note with a popup as one undoable edit. */
export function addNote(doc: DocId, page: number, revision: number, spec: NoteSpec): Promise<TextEditOutcome> {
  if (spec.contents.length > MAX_CONTENTS_CHARS) return refuse('the text is longer than 10,000 characters')
  return invoke<TextEditOutcome>('add_note', { doc, page, revision, spec })
}

/** Adds a free-text box as one undoable edit. */
export function addFreeText(doc: DocId, page: number, revision: number, spec: FreeTextSpec): Promise<TextEditOutcome> {
  if (spec.contents.length > MAX_CONTENTS_CHARS) return refuse('the text is longer than 10,000 characters')
  return invoke<TextEditOutcome>('add_free_text', { doc, page, revision, spec })
}

/** Adds a freehand drawing (all its strokes) as one undoable edit. */
export function addInk(doc: DocId, page: number, revision: number, spec: InkSpec): Promise<TextEditOutcome> {
  const points = spec.strokes.reduce((sum, stroke) => sum + stroke.length, 0)
  if (spec.strokes.length === 0 || points === 0) return refuse('draw something first')
  if (spec.strokes.length > MAX_STROKES || spec.strokes.some((s) => s.length > MAX_POINTS_PER_STROKE) || points > MAX_POINTS_TOTAL) {
    return refuse('the drawing has too many strokes or points')
  }
  return invoke<TextEditOutcome>('add_ink', { doc, page, revision, spec })
}

/** Moves, resizes, recolours or edits an annotation made by this editor, as one undoable edit. */
export function addShape(doc: DocId, page: number, revision: number, spec: ShapeSpec): Promise<TextEditOutcome> {
  return invoke<TextEditOutcome>('add_shape', { doc, page, revision, spec })
}

export function updateAnnotation(doc: DocId, page: number, revision: number, id: number, patch: AnnotationPatch): Promise<DocInfo> {
  if (patch.contents !== undefined && patch.contents.length > MAX_CONTENTS_CHARS) return refuse('the text is longer than 10,000 characters')
  return invoke<DocInfo>('update_annotation', { doc, page, revision, id, patch })
}

/** Field, widget and signature-field counts of the whole form. */
function imageBytes(bytes: Uint8Array | number[]): Promise<number[]> | number[] {
  // Same limit and wording as the app, checked before the (large) copy into a JSON array.
  if (bytes.length > MAX_SIGNATURE_IMAGE_BYTES) {
    return Promise.reject({ kind: 'InvalidRequest', message: 'the image is larger than 25 MB' })
  }
  return Array.from(bytes)
}

/** Draws a PNG or JPEG on a page filling `rect`, as one undoable edit. Sent as a plain byte array. */
export async function placeImage(doc: DocId, page: number, revision: number, rect: RectPt, bytes: Uint8Array | number[]): Promise<TextEditOutcome> {
  return invoke<TextEditOutcome>('place_image', { doc, page, revision, rect, bytes: await imageBytes(bytes) })
}

/** The images this editor placed on a page. */
export function listPageImages(doc: DocId, page: number, revision: number): Promise<PageImage[]> {
  return invoke<PageImage[]>('list_page_images', { doc, page, revision })
}

/** Moves or resizes an added image to `rect`, or deletes it when `rect` is null. */
export function reviseImage(doc: DocId, page: number, revision: number, id: string, rect: RectPt | null): Promise<DocInfo> {
  return invoke<DocInfo>('revise_image', { doc, page, revision, id, rect })
}

/** Swaps an added image's picture, keeping its centre and width. */
export async function replaceImage(doc: DocId, page: number, revision: number, id: string, bytes: Uint8Array | number[]): Promise<DocInfo> {
  return invoke<DocInfo>('replace_image', { doc, page, revision, id, bytes: await imageBytes(bytes) })
}

export function listPageObjects(doc: DocId, page: number, revision: number): Promise<PageObjectInfo[]> {
  return invoke<PageObjectInfo[]>('list_page_objects', { doc, page, revision })
}

export function reviseForeignObject(doc: DocId, page: number, revision: number, id: string, change: ForeignObjectChange): Promise<DocInfo> {
  return invoke<DocInfo>('revise_foreign_object', { doc, page, revision, id, change })
}

export async function replaceForeignImage(doc: DocId, page: number, revision: number, id: string, bytes: Uint8Array | number[]): Promise<DocInfo> {
  return invoke<DocInfo>('replace_foreign_image', { doc, page, revision, id, bytes: await imageBytes(bytes) })
}

export function getFormInfo(doc: DocId): Promise<FormInfo> {
  return invoke<FormInfo>('form_info', { doc })
}

/** The form widgets on a page, in field-tree order. */
export function listFormFields(doc: DocId, page: number, revision: number): Promise<FormFieldInfo[]> {
  return invoke<FormFieldInfo[]>('list_form_fields', { doc, page, revision })
}

/** Fills a form field as one undoable edit. */
export function setFieldValue(doc: DocId, page: number, revision: number, patch: FieldPatch): Promise<DocInfo> {
  const { value } = patch
  const long = (value.kind === 'text' && value.text.length > MAX_CONTENTS_CHARS)
    || (value.kind === 'choice' && value.values.some((v) => v.length > MAX_CONTENTS_CHARS))
  if (long) return refuse('the text is longer than 10,000 characters')
  return invoke<DocInfo>('set_field_value', { doc, page, revision, patch })
}

export function listAnnotations(doc: DocId, page: number, revision: number): Promise<AnnotationInfo[]> {
  return invoke<AnnotationInfo[]>('list_annotations', { doc, page, revision })
}

/** Deletes an annotation with its popup and replies as one undoable edit. */
export function deleteAnnotation(doc: DocId, page: number, revision: number, id: number): Promise<DocInfo> {
  return invoke<DocInfo>('delete_annotation', { doc, page, revision, id })
}

export function deleteSignature(id: string): Promise<void> {
  return invoke<void>('delete_signature', { id })
}

export function getTextBlocks(doc: DocId, page: number): Promise<TextBlock[]> {
  return invoke<TextBlock[]>('get_text_blocks', { doc, page })
}

/** `frame` moves and resizes the block (displayed points); omit it to edit in place. */
/**
 * Replaces a block that is only flagged "text the editor cannot rewrite yet": its text is removed
 * and `content` is written as a text box in `frame` (the box the user placed). Empty content deletes it.
 */
export function replaceUnmappedBlock(doc: DocId, page: number, block: number, revision: number, content: unknown, frame?: RectPt): Promise<TextEditOutcome> {
  return invoke<TextEditOutcome>('replace_unmapped_block', { doc, page, block, revision, content, frame: frame ?? null })
}

/** Opens the native print dialog for this window; the page must already hold the print sheet. */
export function printWindow(): Promise<void> {
  return invoke<void>('print_window')
}

export function getTextTables(doc: DocId, page: number): Promise<TextTable[]> {
  return invoke<TextTable[]>('get_text_tables', { doc, page })
}

export function editTextBlock(doc: DocId, page: number, block: number, revision: number, content: unknown, frame?: RectPt): Promise<TextEditOutcome> {
  return invoke<TextEditOutcome>('edit_text_block', { doc, page, block, revision, content, frame: frame ?? null })
}

export function previewTextLayout(doc: DocId, page: number, block: number, revision: number, content: unknown, frame?: RectPt): Promise<LayoutPreview> {
  return invoke<LayoutPreview>('preview_text_layout', { doc, page, block, revision, content, frame: frame ?? null })
}

export function listFontFamilies(): Promise<string[]> {
  return invoke<string[]>('list_font_families')
}

export function newDocument(widthPt: number, heightPt: number, pages: number): Promise<DocInfo> {
  return invoke<DocInfo>('new_document', { widthPt, heightPt, pages })
}

export function insertTextBlock(doc: DocId, page: number, revision: number, rect: RectPt, content: unknown): Promise<TextEditOutcome> {
  return invoke<TextEditOutcome>('insert_text_block', { doc, page, revision, rect, content })
}

export function previewTextBox(doc: DocId, page: number, revision: number, rect: RectPt, content: unknown): Promise<LayoutPreview> {
  return invoke<LayoutPreview>('preview_text_box', { doc, page, revision, rect, content })
}

// Windows. Paths passed here must already be granted in Rust (a dialog or a drop).
export function openWindow(path?: string): Promise<void> {
  return invoke<void>('open_window', { path: path ?? null })
}

/** The file this window was opened for, handed out once by Rust; null for none. */
export function takeStartupPath(): Promise<string | null> {
  return invoke<string | null>('take_startup_path')
}

/** Focuses the window that already has `path` open; resolves to its label, or null. */
export function focusWindowWith(path: string): Promise<string | null> {
  return invoke<string | null>('focus_window_with', { path })
}

/** Stops a ⌘Q in progress after this window refused to close. */
export function quitCancelled(): Promise<void> {
  return invoke<void>('quit_cancelled')
}

export function reviseSignature(doc: DocId, page: number, revision: number, stamp: number, rect: RectPt | null): Promise<DocInfo> {
  return invoke('revise_signature', { doc, page, revision, stamp, rect })
}

export function getSignatureStamps(doc: DocId, page: number, revision: number): Promise<{ id: number; page: number; rect: RectPt; rotation: number }[]> {
  return invoke('get_signature_stamps', { doc, page, revision })
}

export function ocrPages(doc: DocId, revision: number): Promise<{ pages: OcrPageInfo[] }> {
  return invoke('ocr_pages', { doc, revision })
}

export function ocrAvailability(): Promise<OcrAvailability> {
  return invoke('ocr_availability')
}

export function scanEligibility(doc: DocId, revision: number): Promise<ScanEligibility> {
  return invoke('scan_eligibility', { doc, revision })
}

export function prepareSearchable(
  doc: DocId, revision: number, pages: number[], languages: string[], onProgress: (progress: OcrProgress) => void,
  level: OcrRecognitionLevel = 'accurate', maxDpi?: number,
): Promise<OcrPreparation> {
  const channel = new Channel<OcrProgress>()
  channel.onmessage = onProgress
  const choice = {
    ...(level === 'fast' ? { recognitionLevel: level } : {}),
    ...(maxDpi ? { maxDpi } : {}),
  }
  const options = Object.keys(choice).length ? { options: choice } : {}
  return invoke('prepare_searchable', { doc, revision, pages, languages, onProgress: channel, ...options })
}

export function commitSearchable(preparationId: string): Promise<DocInfo> {
  return invoke('commit_searchable', { preparationId })
}

export function cancelSearchable(doc: DocId): Promise<void> {
  return invoke('cancel_searchable', { doc })
}

export function scanEditPages(doc: DocId, revision: number): Promise<{ pages: OcrPageInfo[] }> {
  return invoke('scan_edit_pages', { doc, revision })
}

export function prepareScanEdit(
  doc: DocId, revision: number, page: number, languages: string[], onProgress: (progress: OcrProgress) => void,
): Promise<ScanEditPreparation> {
  const channel = new Channel<OcrProgress>()
  channel.onmessage = onProgress
  return invoke('prepare_scan_edit', { doc, revision, page, languages, onProgress: channel })
}

export function scanModelInstalled(): Promise<boolean> {
  return invoke('scan_model_installed')
}

export function scanModelEnabled(): Promise<boolean> {
  return invoke('scan_model_enabled')
}

export function setScanModelEnabled(enabled: boolean): Promise<void> {
  return invoke('set_scan_model_enabled', { enabled })
}

export type ScanModelProgress =
  | { stage: 'downloading'; received: number; total: number }
  | { stage: 'preparing' }

export function installScanModel(onProgress: (progress: ScanModelProgress) => void): Promise<void> {
  const channel = new Channel<ScanModelProgress>()
  channel.onmessage = onProgress
  return invoke('install_scan_model', { onProgress: channel })
}

export function removeScanModel(): Promise<void> {
  return invoke('remove_scan_model')
}

export interface ScanRetry {
  preview: number[]
  readings: { method: string; text: string }[]
}

export function retryScanLine(preparationId: string, lineId: number): Promise<ScanRetry> {
  return invoke('retry_scan_line', { preparationId, lineId })
}

export function reconstructScanEdit(preparationId: string, lineId: number): Promise<ArrayBuffer> {
  return invoke('reconstruct_scan_edit', { preparationId, lineId })
}

export function previewScanEdit(preparationId: string, lineId: number, content: unknown, frame?: RectPt): Promise<LayoutPreview> {
  return invoke('preview_scan_edit', { preparationId, lineId, content, frame })
}

export function commitScanEdit(preparationId: string, lineId: number, content: unknown, frame?: RectPt): Promise<TextEditOutcome> {
  return invoke('commit_scan_edit', { preparationId, lineId, content, frame })
}
