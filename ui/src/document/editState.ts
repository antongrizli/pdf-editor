import type { DocInfo } from '../api/types'


/** Keeps the current page inside a document that may have shrunk; 0 for an empty document. */
export function clampPage(page: number, count: number): number {
  if (count <= 0) return 0
  return Math.min(Math.max(page, 0), count - 1)
}

/**
 * The document state to keep once an edit resolves to `next`: `next` only when it belongs to
 * the open document and is not older than what is shown (responses may settle out of order,
 * or after another document was opened); otherwise `prev` unchanged.
 */
export function adoptEdit(prev: DocInfo | null, next: DocInfo): DocInfo | null {
  if (!prev || prev.id !== next.id || next.revision < prev.revision) return prev
  return next
}
