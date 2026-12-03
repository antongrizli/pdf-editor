import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { CSSProperties, ReactNode } from 'react'
import { nextTileGen, tileUrl } from '../api/tiles'
import { pageRevision } from '../api/types'
import type { DocInfo, SearchHit } from '../api/types'
import { layoutPages, pageAtOffset, PAGE_GAP_CSS, PT_TO_CSS, visibleTiles } from './layout'

interface Props {
  doc: DocInfo
  zoom: number
  hits: SearchHit[]
  activeHit: number
  scrollToPage?: number
  /** Change to re-trigger a jump to the same page. */
  scrollNonce?: number
  onPageChange(page: number): void
  renderOverlay?(page: number, scale: number): ReactNode
}

const SETTLE_MS = 90

/**
 * One tile image. Its address follows the viewport generation only until it has loaded, so
 * the engine can drop stale work while a shown tile is never fetched again.
 */
function Tile({ src, alt, priority, style }: {
  src: string
  alt: string
  priority: 'high' | 'low'
  style: CSSProperties
}) {
  const [loaded, setLoaded] = useState<string>()
  return (
    <img
      className="tile"
      src={loaded ?? src}
      alt={alt}
      decoding="async"
      {...({ fetchpriority: priority } as Record<string, string>)}
      draggable={false}
      onLoad={(e) => setLoaded(e.currentTarget.getAttribute('src') ?? undefined)}
      style={style}
    />
  )
}

export default function PageView({ doc, zoom, hits, activeHit, scrollToPage, scrollNonce, onPageChange, renderOverlay }: Props) {
  const ref = useRef<HTMLDivElement>(null)
  const [size, setSize] = useState({ w: 0, h: 0 })
  const [view, setView] = useState({ top: 0, left: 0 })
  // Position the tile window is computed for; trails `view` while scrolling fast (see onScroll).
  const [tileView, setTileView] = useState({ top: 0, left: 0 })
  const [genState, setGenState] = useState(() => ({ docId: doc.id, zoom, gen: nextTileGen() }))
  let gen = genState.gen
  if (genState.docId !== doc.id || genState.zoom !== zoom) {
    gen = nextTileGen()
    setGenState({ docId: doc.id, zoom, gen })
  }
  const tileViewRef = useRef(tileView)
  const settle = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const scrollTop = view.top
  const raf = useRef(0)
  const live = useRef({ top: 0, left: 0, h: 0, w: 0 }) // live scroll/viewport metrics, valid before layout changes
  const commitTiles = useCallback((top: number, left: number) => {
    const next = { top, left }
    tileViewRef.current = next
    setTileView(next)
  }, [])
  // Programmatic scroll/zoom: show the new position's tiles immediately.
  const jumpTo = useCallback(
    (el: HTMLElement, bumpGen = true) => {
      live.current.top = el.scrollTop
      live.current.left = el.scrollLeft
      clearTimeout(settle.current)
      setView({ top: el.scrollTop, left: el.scrollLeft })
      if (bumpGen) setGenState((prev) => ({ ...prev, gen: nextTileGen() }))
      commitTiles(el.scrollTop, el.scrollLeft)
    },
    [commitTiles],
  )
  const lastPage = useRef(-1)
  const prev = useRef<{ boxes: ReturnType<typeof layoutPages>; zoom: number }>({ boxes: [], zoom })

  const boxes = useMemo(() => layoutPages(doc.pages, zoom, size.w), [doc.pages, zoom, size.w])
  const totalHeight = boxes.length ? boxes[boxes.length - 1].top + boxes[boxes.length - 1].height + PAGE_GAP_CSS : 0
  const dpr = window.devicePixelRatio || 1

  // Track the container size.
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const measure = () => {
      live.current.h = el.clientHeight
      live.current.w = el.clientWidth
      setSize({ w: el.clientWidth, h: el.clientHeight })
    }
    measure()
    const ro = new ResizeObserver(measure)
    ro.observe(el)
    return () => ro.disconnect()
  }, [])

  // rAF-throttled scroll tracking.
  useEffect(() => {
    const el = ref.current
    if (!el) return
    const onScroll = () => {
      live.current.top = el.scrollTop
      live.current.left = el.scrollLeft
      if (raf.current) return
      raf.current = requestAnimationFrame(() => {
        raf.current = 0
        const top = el.scrollTop
        const left = el.scrollLeft
        setView({ top, left })
        // Request new tiles at once only while the viewport is still inside the window already
        // requested (slow scroll: cheap prefetch); otherwise wait for scrolling to pause so fast
        // scrolls do not queue renders for positions that are scrolled past. Tiles already on
        // screen stay until the window moves.
        const t = tileViewRef.current
        const { h, w } = live.current
        const inside = top >= t.top - h && top + h <= t.top + 2 * h && left >= t.left - w && left + w <= t.left + 2 * w
        clearTimeout(settle.current)
        if (inside) commitTiles(top, left)
        else {
          settle.current = setTimeout(() => {
            setGenState((prev) => ({ ...prev, gen: nextTileGen() }))
            commitTiles(el.scrollTop, el.scrollLeft)
          }, SETTLE_MS)
        }
      })
    }
    el.addEventListener('scroll', onScroll, { passive: true })
    return () => {
      el.removeEventListener('scroll', onScroll)
      clearTimeout(settle.current)
      cancelAnimationFrame(raf.current)
      raf.current = 0
    }
  }, [commitTiles])

  // Keep the page under the viewport centre when the zoom changes.
  useLayoutEffect(() => {
    const el = ref.current
    const old = prev.current
    prev.current = { boxes, zoom }
    if (!el || old.zoom === zoom || old.boxes.length !== boxes.length || boxes.length === 0) return
    const oldBox = (() => {
      const centre = live.current.top + live.current.h / 2
      const idx = pageAtOffset(old.boxes, centre)
      const b = old.boxes[idx]
      return { idx, frac: b.height > 0 ? (centre - b.top) / b.height : 0 }
    })()
    const nb = boxes[oldBox.idx]
    const top = nb.top + (Number.isFinite(oldBox.frac) ? oldBox.frac : 0) * nb.height - live.current.h / 2
    el.scrollTop = Math.max(0, top)
    jumpTo(el, false)
  }, [boxes, zoom, jumpTo])

  useEffect(() => {
    const el = ref.current
    if (!el || scrollToPage === undefined || !boxes[scrollToPage]) return
    el.scrollTop = boxes[scrollToPage].top - PAGE_GAP_CSS
    jumpTo(el)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scrollToPage, scrollNonce])

  // Scroll the active search hit into view.
  useEffect(() => {
    const el = ref.current
    const hit = hits[activeHit]
    if (!el || !hit || !boxes[hit.page]) return
    const y = boxes[hit.page].top + (hit.rects[0]?.y ?? 0) * zoom * PT_TO_CSS
    if (y < el.scrollTop || y > el.scrollTop + size.h) {
      el.scrollTop = Math.max(0, y - size.h / 3)
      jumpTo(el)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hits, activeHit])

  const page = boxes.length ? pageAtOffset(boxes, scrollTop + size.h / 2) : 0
  useEffect(() => {
    if (page !== lastPage.current) {
      lastPage.current = page
      onPageChange(page)
    }
  }, [page, onPageChange])

  const tiles = useMemo(
    () => visibleTiles(boxes, doc.pages, tileView.top, size.h, tileView.left, size.w, zoom, dpr),
    [boxes, doc.pages, tileView, size.h, size.w, zoom, dpr],
  )
  const k = zoom * PT_TO_CSS

  return (
    <div ref={ref} className="pageview" data-testid="pageview">
      <div className="pageview-spacer" style={{ height: totalHeight }}>
        {boxes.map((b) => {
          const rev = pageRevision(doc, b.index)
          return (
            <div key={b.index} className="page" style={{ top: b.top, left: b.left, width: b.width, height: b.height }}>
              {tiles
                .filter((t) => t.page === b.index)
                .map((t) => (
                  <Tile
                    // Revision in the key: a fresh <img> after an edit, never old pixels in place.
                    key={`${doc.id}/${rev}/${t.scaleMilli}/${t.x}/${t.y}`}
                    src={tileUrl(doc.id, t, rev, undefined, { gen, prio: t.visible !== false ? 'visible' : 'prefetch' })}
                    alt={`Page ${b.index + 1} tile`}
                    priority={t.visible !== false ? 'high' : 'low'}
                    style={{ left: t.x / dpr, top: t.y / dpr, width: t.w / dpr, height: t.h / dpr }}
                  />
                ))}
              {hits.flatMap((h, hi) =>
                h.page !== b.index
                  ? []
                  : h.rects.map((r, ri) => (
                      <div
                        key={`${hi}-${ri}`}
                        data-testid={`hit-${hi}-${ri}`}
                        className={hi === activeHit ? 'hit hit-active' : 'hit'}
                        style={{ left: r.x * k, top: r.y * k, width: r.w * k, height: r.h * k }}
                      />
                    )),
              )}
              {renderOverlay?.(b.index, k)}
            </div>
          )
        })}
      </div>
    </div>
  )
}
