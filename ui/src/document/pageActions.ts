import type { PageInfo } from '../api/types'

export type PageAction =
  | 'rotateLeft'
  | 'rotateRight'
  | 'delete'
  | 'insertBlankBefore'
  | 'insertBlankAfter'
  | 'insertFromFile'
  | 'extract'

/** What to ask the core for; page indices are 0-based. */
export type PageCall =
  | { kind: 'rotate'; pages: number[]; quarterTurns: 1 | -1 }
  | { kind: 'delete'; pages: number[] }
  | { kind: 'insertBlank'; at: number; widthPt: number; heightPt: number }
  | { kind: 'insertFromFile'; at: number }
  | { kind: 'extract'; pages: number[] }
  | { kind: 'refuse'; message: string }

export const KEEP_ONE_PAGE = 'A document must keep at least one page.'

/** `targets` = selection, or [currentPage] when the selection is empty. */
export function planPageAction(action: PageAction, targets: number[], pages: PageInfo[]): PageCall {
  const t = [...new Set(targets)].filter((p) => p >= 0 && p < pages.length).sort((a, b) => a - b)
  if (t.length === 0) return { kind: 'refuse', message: 'No pages are selected.' }
  const first = t[0]
  const last = t[t.length - 1]
  switch (action) {
    case 'rotateLeft':
      return { kind: 'rotate', pages: t, quarterTurns: -1 }
    case 'rotateRight':
      return { kind: 'rotate', pages: t, quarterTurns: 1 }
    case 'delete':
      return t.length >= pages.length ? { kind: 'refuse', message: KEEP_ONE_PAGE } : { kind: 'delete', pages: t }
    case 'insertBlankBefore':
    case 'insertBlankAfter': {
      const at = action === 'insertBlankBefore' ? first : last + 1
      const ref = pages[at === 0 ? 0 : at - 1]
      return { kind: 'insertBlank', at, widthPt: ref.widthPt, heightPt: ref.heightPt }
    }
    case 'insertFromFile':
      return { kind: 'insertFromFile', at: last + 1 }
    case 'extract':
      return { kind: 'extract', pages: t }
  }
}

/** "/d/Report.pdf" → "/d/Report (extract).pdf" */
export function extractDefaultPath(docPath: string): string {
  return `${docPath.replace(/\.pdf$/i, '')} (extract).pdf`
}
