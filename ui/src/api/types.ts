// Mirrors the Rust serde output of crates/pdf-core (types.rs, error.rs) exactly.
export type DocId = number

export interface PageInfo {
  index: number
  widthPt: number
  heightPt: number
  rotationDeg: number
}
export interface DocInfo {
  id: DocId
  path: string | null
  title: string
  pages: PageInfo[]
  encrypted: boolean
  /** Bumps on every content change, including undo and redo. */
  revision: number
  /** Per-page revision numbers; falls back to `revision` when absent. */
  pageRevisions?: number[]
  /** The content differs from what was last opened or saved. */
  dirty: boolean
  canUndo: boolean
  canRedo: boolean
}

export function pageRevision(doc: Pick<DocInfo, 'revision' | 'pageRevisions'>, page: number): number {
  return doc.pageRevisions?.[page] ?? doc.revision
}
export interface OutlineItem {
  title: string
  /** 0-based target page; null when it has no target or the page was deleted. */
  page: number | null
  children: OutlineItem[]
}
export interface RectPt {
  x: number
  y: number
  w: number
  h: number
}
/** Text under a drag and one rectangle per line, in displayed page points. */
export interface TextSelection {
  text: string
  rects: RectPt[]
}
export type MarkupKind = 'highlight' | 'underline' | 'strikeout'
export interface MarkupSpec {
  kind: MarkupKind
  color: [number, number, number]
  rects: RectPt[]
}
/** An image this editor placed on a page; `id` survives save and reopen. */
export interface PageObjectInfo {
  id: string
  kind: 'image' | 'path'
  rect: RectPt
  ours: boolean
  editable: boolean
  reason: string | null
}

export type ForeignObjectChange =
  | { kind: 'move'; dx: number; dy: number }
  | { kind: 'resizeImage'; rect: RectPt }
  | { kind: 'delete' }

export interface PageImage {
  id: string
  page: number
  rect: RectPt
  /** 0, 90, -90 or 180. */
  rotation: number
}
export type FieldKind = 'text' | 'checkbox' | 'radio' | 'combo' | 'list' | 'pushbutton' | 'signature'
export type FieldValue =
  | { kind: 'text'; text: string }
  | { kind: 'checked'; on: boolean }
  | { kind: 'choice'; values: string[] }
  | { kind: 'none' }
export interface ChoiceOption {
  export: string
  label: string
}
/** One widget of a form field on a page. */
export interface FormFieldInfo {
  /** The terminal field's object number; a fill is addressed by it. */
  field: number
  widget: number
  name: string
  kind: FieldKind
  rect: RectPt
  value: FieldValue
  options: ChoiceOption[]
  /** Checkbox and radio widgets: the name of this widget's "on" state. */
  onState: string | null
  readOnly: boolean
  required: boolean
  multiline: boolean
  password: boolean
  comb: boolean
  maxLen: number | null
  /** 0 left, 1 centre, 2 right. */
  align: number
  multiSelect: boolean
  /** A combo that accepts typed text. */
  editable: boolean
  /** Rank in the page's tab order. */
  tab: number
}
export interface FormInfo {
  fields: number
  widgets: number
  /** XFA data present: values are not recalculated. */
  xfa: boolean
  hasSignatureFields: boolean
}
export interface FieldPatch {
  field: number
  value: FieldValue
}
/** A sticky note: its icon's top-left corner in displayed page points. */
export interface NoteSpec {
  point: [number, number]
  contents: string
  color: [number, number, number]
}
export interface FreeTextSpec {
  rect: RectPt
  contents: string
  color: [number, number, number]
  /** 6 to 72 points. */
  fontSize: number
}
export interface InkSpec {
  /** Strokes of displayed page points: at most 64, 5 000 points each, 50 000 in total. */
  strokes: [number, number][][]
  color: [number, number, number]
  /** 0.5 to 20 points. */
  width: number
}
export type ShapeEndpoints = [[number, number], [number, number]]
export type ShapeKind = 'line' | 'arrow' | 'rectangle' | 'ellipse'

export interface ShapeSpec {
  kind: ShapeKind
  rect: RectPt
  fromTo?: ShapeEndpoints
  stroke: [number, number, number]
  width: number
  fill?: [number, number, number]
}

/** A change to an annotation made by this editor; every field is optional but one is required. */
export interface AnnotationPatch {
  rect?: RectPt
  fromTo?: ShapeEndpoints
  color?: [number, number, number]
  contents?: string
  fontSize?: number
  width?: number
  fill?: [number, number, number]
  noFill?: boolean
}
/** An annotation already on a page; `id` is its PDF object number and survives Undo and Redo. */
export interface AnnotationInfo {
  id: number
  subtype: string
  rect: RectPt
  /** Ordered line endpoints in displayed page points. */
  fromTo?: ShapeEndpoints | null
  color: [number, number, number] | null
  contents: string
  /** Made by this editor: it can be moved, resized, recoloured and edited. */
  editable: boolean
  /** Free text only: its font size in points. */
  fontSize: number | null
  /** Ink and shapes: line width in points. */
  lineWidth: number | null
  fill: [number, number, number] | null
}
export interface SearchHit {
  page: number
  rects: RectPt[]
}
export interface SaveOutcome {
  path: string
  backup: string | null
  encryptionDropped: boolean
}

/** valid: intact and covers the whole file; validButChanged: intact, but bytes were
 * added after signing; modified: covered bytes or the signature changed; unknown:
 * the signature cannot be read or checked. */
export type SigStatus = 'valid' | 'validButChanged' | 'modified' | 'unknown'
export interface SignatureInfo {
  signer: string
  /** RFC 3339, from the signature's /M (else the CMS signing time). */
  signedAt: string | null
  status: SigStatus
  coversWholeFile: boolean
}
/** Adjacently tagged; only `signed` carries a list. Only `signed` warns before editing. */
export type SignatureState =
  | { kind: 'none' | 'emptyField' | 'unreadable' }
  | { kind: 'signed'; signatures: SignatureInfo[] }

export type Target = { kind: 'percent'; value: number } | { kind: 'maxBytes'; value: number }

export type SkipReason =
  | 'jpeg2000' | 'jbig2' | 'ccitt' | 'otherFilter' | 'cmyk' | 'indexed' | 'otherColorSpace'
  | 'bitDepth' | 'masked' | 'inline' | 'unplaced' | 'tooLarge' | 'damaged'

export interface CompressReport {
  bytesBefore: number
  bytesAfter: number
  steps: { step: string; bytesSaved: number }[]
  images: {
    total: number
    recompressed: number
    kept: number
    skipped: { reason: SkipReason; count: number }[]
  }
  settings: {
    imageDpi: number | null
    jpegQuality: number
    stripMetadata: boolean
    removeUnused: boolean
    recompressStreams: boolean
  }
}

export type SourceOrigin = 'file' | 'unsavedEdits' | 'newDocument' | 'changedOnDisk'

export interface CompressPreview {
  preview: DocInfo
  sourceRevision: number
  origin: SourceOrigin
  report: CompressReport
  target: number
  targetMet: boolean
  rasterizedPages?: number[]
  accessibilityTagsRemoved?: boolean
}

export type CompressProgress =
  | { stage: 'lossless' }
  | { stage: 'rung'; index: number; dpi: number; quality: number; imagesDone: number; imagesTotal: number }
  | { stage: 'refine'; dpi: number; quality: number }
  | { stage: 'rasterize'; page: number }

// Adjacently tagged: {kind, message}; unit variants carry no message.
export type CoreError =
  | { kind: 'Io' | 'InvalidPdf' | 'Pdfium' | 'InvalidRequest'; message: string }
  | { kind: 'PasswordRequired' | 'WrongPassword' | 'WorkerGone' | 'Stale' | 'TextReadBack' | 'Cancelled' }
  | { kind: 'UnknownDoc'; message: number }
  | { kind: 'PageOutOfRange'; message: { page: number; count: number } }

export type ComplexReason =
  | 'rotated' | 'skewed' | 'type3Font' | 'inFormXObject' | 'invisibleText'
  | 'clipped' | 'covered' | 'columnGaps' | 'tableLike' | 'nonFillRender'
  | 'sourceUnmapped' | 'duplicatedText'

export interface TextBlock {
  id: number
  page: number
  revision: number
  rect: RectPt
  confidence: number
  editable: boolean
  reasons: ComplexReason[]
  content: { paragraphs: TextParagraph[] }
  lineHeightPt: number
  /** For a block that can be replaced by a text box: the box the new text would be written into. */
  replaceRect?: RectPt
  scanPatch?: RectPt
}

/** A grid of text cells; every cell's `block` is a block from `getTextBlocks` on the same page. */
export interface TextTable {
  id: number
  page: number
  revision: number
  rect: RectPt
  rows: number
  cols: number
  /** In row-major order. */
  cells: TextTableCell[]
  emptyCellRects?: RectPt[]
}

export interface TextTableCell {
  row: number
  col: number
  block: number
  /** The room the cell has: from its own left edge to just before the next column. */
  rect: RectPt
}

export interface TextParagraph {
  /** List nesting level; absent or 0 outside nested lists. */
  indent?: number
  align: 'left' | 'center' | 'right' | 'justify'
  kind: { type: 'plain' | 'bullet' } | { type: 'heading'; level: number } | { type: 'ordered'; number: number }
  runs: TextRun[]
}

export interface TextRun {
  text: string
  style: {
    family: string
    cssFamily: string
    sizePt: number
    bold: boolean
    italic: boolean
    underline: boolean
    color: string
  }
}

export interface FontNotice {
  requested: string
  substitute: string
  message: string
}

export interface TextEditOutcome {
  info: DocInfo
  notices: FontNotice[]
}

export interface LayoutPreview {
  rect: RectPt
  overlaps: RectPt[]
  exceedsPage: boolean
  /** The text runs below the frame the user set (never true without one). */
  overflowsFrame: boolean
  notices: FontNotice[]
}

export type SignatureKind = 'drawn' | 'typed' | 'image'

/** A saved personal signature. `png` is the normalised PNG (with alpha), as a byte array. */
export interface Signature {
  id: string
  name: string
  kind: SignatureKind
  png: number[]
  widthPx: number
  heightPx: number
}

/** `warnings` names library entries that were damaged and skipped; they never fail the list. */
export interface SignatureLibrary {
  signatures: Signature[]
  warnings: string[]
}

export interface CertificateAppearance {
  page: number
  rect: RectPt
  png?: number[]
}

export interface OcrAvailability {
  available: boolean
  platformSupported: boolean
  osSupported: boolean
  computeSupported: boolean
  reason: string | null
  detail: string | null
}

export type OcrRecognitionLevel = 'accurate' | 'fast'

export interface ScanEligibility {
  ocrPages: number[]
  scanEditPages: number[]
  availability?: OcrAvailability
}

export interface OcrPageInfo {
  page: number
  eligible: boolean
}

export interface OcrProgress {
  stage: 'waiting' | 'rasterizing' | 'recognizing' | 'prepared'
  completed: number
  total: number
  page?: number | null
}

export interface OcrPreparation {
  preparationId: string
  recognizedPages: number
  skippedPages: number
}

export interface ScanEditLine {
  id: number
  text: string
  rect: RectPt
  frame: RectPt
  paper: [number, number, number] | null
  reconstructBackground?: boolean
  sizePt: number
  reason: string | null
}

export interface ScanEditPreparation {
  preparationId: string
  lines: ScanEditLine[]
}
