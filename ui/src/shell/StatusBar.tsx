interface Props {
  /** The current page, zero-based. */
  page: number
  pageCount: number
  zoom: number
  /** Words in the open text area, or null when none is open. */
  words: number | null
  dirty: boolean
  /** Background work to announce, such as a running compression. */
  busy: string | null
  signature?: string
}

export function countWords(text: string): number {
  const trimmed = text.trim()
  return trimmed === '' ? 0 : trimmed.split(/\s+/).length
}

export default function StatusBar({ page, pageCount, zoom, words, dirty, busy, signature }: Props) {
  return (
    <footer className="statusbar">
      {pageCount > 0 && <span>{`Page ${page + 1} of ${pageCount}`}</span>}
      <span>{Math.round(zoom * 100)}%</span>
      {words !== null && <span>{words === 1 ? '1 word' : `${words} words`}</span>}
      {signature && <span>{signature}</span>}
      <span className="statusbar-spacer" />
      <span aria-live="polite">{busy}</span>
      <span className={dirty ? 'statusbar-dirty' : undefined}>{dirty ? 'Unsaved changes' : 'All changes saved'}</span>
    </footer>
  )
}
