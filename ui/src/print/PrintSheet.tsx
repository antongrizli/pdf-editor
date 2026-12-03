import { useRef } from 'react'
import { tileUrl } from '../api/tiles'
import { pageRevision } from '../api/types'
import type { DocInfo } from '../api/types'
import './print.css'

/** Printing renders one image per page; a long document would need too much memory. */
export const MAX_PRINT_PAGES = 100

const TARGET_SCALE = 2 // 144 dpi
const MAX_EDGE_PX = 2048 // the core's largest tile

/** Pixels per point for a whole page in one tile: 144 dpi, less for a page too big for a tile. */
export function printScale(widthPt: number, heightPt: number): number {
  return Math.min(TARGET_SCALE, Math.floor((MAX_EDGE_PX / Math.max(widthPt, heightPt)) * 1000) / 1000)
}

/**
 * The pages as images, shown only to the printer: the native print dialog prints the web view,
 * and the screen styles hide this sheet. Open the dialog only after every page has rendered.
 */
export default function PrintSheet({ doc, onReady, onPageError }: {
  doc: DocInfo
  onReady(): void
  onPageError(page: number): void
}) {
  const loaded = useRef(new Set<number>())
  const complete = useRef(false)
  const pageLoaded = (page: number) => {
    if (complete.current) return
    loaded.current.add(page)
    if (loaded.current.size === doc.pages.length) {
      complete.current = true
      onReady()
    }
  }
  const pageFailed = (page: number) => {
    if (complete.current) return
    complete.current = true
    onPageError(page)
  }
  return (
    <div className="print-sheet" aria-hidden="true">
      {doc.pages.map((page) => {
        const scale = printScale(page.widthPt, page.heightPt)
        const w = Math.ceil(page.widthPt * scale)
        const h = Math.ceil(page.heightPt * scale)
        const key = { page: page.index, scaleMilli: Math.round(scale * 1000), x: 0, y: 0, w, h }
        return (
          <div className="print-page" key={page.index} style={{ aspectRatio: `${w} / ${h}` }}>
            <img
              alt=""
              decoding="async"
              src={tileUrl(doc.id, key, pageRevision(doc, page.index), undefined, { format: 'png' })}
              onLoad={() => pageLoaded(page.index)}
              onError={() => pageFailed(page.index)}
            />
          </div>
        )
      })}
    </div>
  )
}
