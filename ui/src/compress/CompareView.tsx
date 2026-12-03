import { useId, useLayoutEffect, useRef, useState } from 'react'
import type { ReactNode } from 'react'
import { tileUrl } from '../api/tiles'
import { pageRevision } from '../api/types'
import type { DocInfo, RectPt, SearchHit } from '../api/types'
import { clampPage } from '../document/editState'
import { layoutPages, PAGE_GAP_CSS, PT_TO_CSS, visibleTiles } from '../viewer/layout'
import type { PageBox } from '../viewer/layout'

interface Props {
  original: DocInfo
  compressed: DocInfo | null
  zoom: number
  page: number
  onPage(page: number): void
  progressText?: string
  activeHit?: SearchHit
}

interface Viewport {
  width: number
  height: number
  top: number
  left: number
}

export function CompareView({ original, compressed, zoom, page, onPage, progressText, activeHit }: Props) {
  const id = useId()
  const ref = useRef<HTMLDivElement>(null)
  const [view, setView] = useState<Viewport>({ width: 0, height: 0, top: 0, left: 0 })
  const count = original.pages.length
  const index = clampPage(page, count)
  const columnWidth = view.width / 2
  const originalPage = original.pages[index]
  const compressedPage = compressed?.pages[index]
  const [before] = originalPage ? layoutPages([originalPage], zoom, columnWidth) : []
  const [after] = compressedPage ? layoutPages([compressedPage], zoom, columnWidth) : []
  const contentWidth = Math.max(columnWidth, ...[before, after].map((box) => box ? box.left + box.width + PAGE_GAP_CSS : 0))
  const contentHeight = Math.max(...[before, after].map((box) => box ? box.top + box.height + PAGE_GAP_CSS : 0))
  const overflowWidth = contentWidth - columnWidth
  const pan = Math.min(Math.max(view.left, 0), overflowWidth)
  const dpr = window.devicePixelRatio || 1
  const scale = zoom * PT_TO_CSS
  const activeRects = activeHit?.page === index ? activeHit.rects : undefined
  const firstRect = activeRects?.[0]
  const hitX = firstRect && before ? before.left + firstRect.x * scale : undefined
  const hitY = firstRect && before ? before.top + firstRect.y * scale : undefined

  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const read = () => setView({
      width: el.clientWidth, height: el.clientHeight, top: el.scrollTop, left: el.scrollLeft,
    })
    read()
    const observer = new ResizeObserver(read)
    observer.observe(el)
    el.addEventListener('scroll', read, { passive: true })
    return () => {
      observer.disconnect()
      el.removeEventListener('scroll', read)
    }
  }, [])

  useLayoutEffect(() => {
    if (ref.current) {
      ref.current.scrollTop = 0
      ref.current.scrollLeft = 0
    }
  }, [original.id, index])

  useLayoutEffect(() => {
    const el = ref.current
    if (!el || columnWidth <= 0 || view.height <= 0 || hitX === undefined || hitY === undefined) return
    if (hitX < el.scrollLeft || hitX > el.scrollLeft + columnWidth) {
      el.scrollLeft = Math.max(0, hitX - columnWidth / 3)
    }
    if (hitY < el.scrollTop || hitY > el.scrollTop + view.height) {
      el.scrollTop = Math.max(0, hitY - view.height / 3)
    }
  }, [activeHit, index, hitX, hitY, columnWidth, view.height])

  function renderPage(doc: DocInfo, box: PageBox | undefined, revision: number, highlights?: RectPt[]): ReactNode {
    if (!box) return null
    const tiles = visibleTiles([box], doc.pages, view.top, view.height, pan, columnWidth, zoom, dpr)
    return (
      <div className="page" style={{ top: box.top, left: box.left - pan, width: box.width, height: box.height }}>
        {tiles.map((tile) => (
          <img
            key={`${doc.id}/${revision}/${tile.page}/${tile.scaleMilli}/${tile.x}/${tile.y}`}
            className="tile"
            src={tileUrl(doc.id, tile, revision)}
            alt={`Page ${index + 1} tile`}
            decoding="async"
            draggable={false}
            style={{ left: tile.x / dpr, top: tile.y / dpr, width: tile.w / dpr, height: tile.h / dpr }}
          />
        ))}
        {highlights?.map((rect, i) => (
          <div
            key={i}
            className="hit hit-active"
            aria-hidden="true"
            style={{ left: rect.x * scale, top: rect.y * scale, width: rect.w * scale, height: rect.h * scale }}
          />
        ))}
      </div>
    )
  }

  return (
    <div className="compress-compare">
      <nav className="compress-page-picker" aria-label="Compare pages">
        <button type="button" className="icon-btn" aria-label="Previous page" disabled={index === 0} onClick={() => onPage(index - 1)}>‹</button>
        <span aria-live="polite">{count ? index + 1 : 0} / {count}</span>
        <button type="button" className="icon-btn" aria-label="Next page" disabled={index + 1 >= count} onClick={() => onPage(index + 1)}>›</button>
      </nav>
      <div className="compress-compare-headings">
        <h2 id={`${id}-original`}>Original</h2>
        <h2 id={`${id}-compressed`}>Compressed</h2>
      </div>
      <div className="compress-compare-scroll" ref={ref} tabIndex={0} role="region" aria-label="Page comparison">
        {/* The spacer sets the shared pan range. The columns stay side by side while their pages pan together. */}
        <div style={{ width: view.width + overflowWidth, height: contentHeight }}>
          <div className="compress-compare-columns" style={{ width: view.width, minHeight: contentHeight }}>
            <section aria-labelledby={`${id}-original`}>
              {renderPage(original, before, pageRevision(original, index), activeRects)}
            </section>
            <section aria-labelledby={`${id}-compressed`}>
              {compressed ? renderPage(compressed, after, compressed.pageRevisions?.[index] ?? 0) : (
                progressText && <p className="compress-compare-progress">{progressText}</p>
              )}
            </section>
          </div>
        </div>
      </div>
    </div>
  )
}
