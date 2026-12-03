import type { DropEnter, DropFiles } from '../api/events'

/** What the window is doing when files are dragged over it or dropped on it. */
export interface DropState {
  hasDoc: boolean
  /** The Edit Text tool is on. */
  textMode: boolean
  /** A text block is open (typing or committing): inserting would make it stale and lose the text. */
  blockOpen: boolean
  /** An edit (page op, undo, commit) or a document replacement is still running. */
  editBusy: boolean
  /** A dialog owns the window: password, drop choice, New Document, or a native confirmation. */
  modalOpen: boolean
}

export type DropDecision = 'open' | 'ask' | 'insert' | 'refuseModal' | 'refuseBusy' | 'refuseBlock'

export const DROP_COPY = {
  overlayOpen: 'Drop PDF to open',
  overlayInsert: 'Drop PDF to insert pages',
  overlayNoPdf: 'Only PDF files can be dropped',
  tooMany: 'Drop at most 10 files at a time.',
  noPdf: 'Only PDF files can be dropped.',
  someIgnored: 'Items that are not PDF files were ignored.',
  refuseBlock: 'Finish or cancel the text edit, then drop the file again.',
  refuseBusy: 'An edit is still being applied — drop the file again in a moment.',
  refuseModal: 'Close the open dialog, then drop the file again.',
} as const

/** Precedence: a modal, then an edit in flight, then no document (open), an open block, Edit Text (insert), else ask. */
export function decideDrop(s: DropState): DropDecision {
  if (s.modalOpen) return 'refuseModal'
  if (s.editBusy) return 'refuseBusy'
  if (!s.hasDoc) return 'open'
  if (s.blockOpen) return 'refuseBlock'
  if (s.textMode) return 'insert'
  return 'ask'
}

const refusal = (d: DropDecision): string | null =>
  d === 'refuseBlock' || d === 'refuseBusy' || d === 'refuseModal' ? DROP_COPY[d] : null

/** The overlay text while files are dragged over the window. A refused drag says why. */
export function overlayLabel(e: DropEnter, d: DropDecision): string {
  if (e.tooMany) return DROP_COPY.tooMany
  if (e.pdfCount === 0) return DROP_COPY.overlayNoPdf
  return refusal(d) ?? (d === 'insert' ? DROP_COPY.overlayInsert : DROP_COPY.overlayOpen)
}

/** The banner a drop shows, or null when every dropped item is acted on. */
export function dropBanner(f: DropFiles, d: DropDecision): string | null {
  if (f.tooMany) return DROP_COPY.tooMany
  if (f.paths.length === 0) return DROP_COPY.noPdf
  return refusal(d) ?? (f.rejected > 0 ? DROP_COPY.someIgnored : null)
}

/** The page index a drop inserts at: the strip's `before` index (clamped), or the end of the document. */
export function dropInsertAt(before: number | null, pageCount: number): number {
  return before === null ? pageCount : Math.min(Math.max(before, 0), pageCount)
}
