import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { KeyboardEvent, MouseEvent, PointerEvent } from 'react'
import { thumbUrl } from '../api/tiles'
import { pageRevision } from '../api/types'
import type { DocInfo } from '../api/types'
import Icon from '../shell/icons'
import MenuPopup from './MenuPopup'
import { isNoopMove, moveDestination, nextSelection, thumbDropIndex } from './thumbSelection'

interface Props {
  doc: DocInfo
  currentPage: number
  /** Selected page indices, ascending. */
  selected: number[]
  /** Jump to a page. */
  onSelect(page: number): void
  onSelectionChange(sel: number[]): void
  /** Move `pages` (ascending) so the first lands at index `to`. */
  onMove(pages: number[], to: number): void
  canEditPages: boolean
  onRotate?(page: number, direction: 'rotateLeft' | 'rotateRight'): void
  onAdd?(action: 'insertBlankAfter' | 'insertFromFile'): void
  onContextMenu(page: number, x: number, y: number): void
  /** Delete/Backspace while the strip has focus and something is selected. */
  onDelete(): void
  /** Insertion index for a file being dragged over the strip. */
  externalDropBefore?: number | null
}

const THUMB_CSS_PX = 160
// 4px border (2px*2) + 4px padding (2px*2) + 18px label line-height.
const ROW_CHROME_PX = 26
const STRIP_PAD_PX = 8
const ROW_GAP_PX = 8
const OVERSCAN_ROWS = 4
const FALLBACK_VIEWPORT_PX = 1600
export const DRAG_THRESHOLD_PX = 4
const SCROLL_EDGE_PX = 24
const SCROLL_STEP_PX = 16

interface ThumbBox {
  top: number
  height: number
  w: number
  h: number
}

function computeWindow(
  boxes: ThumbBox[],
  contentHeight: number,
  scrollTop: number,
  viewportHeight: number,
): [number, number] {
  const count = boxes.length
  if (count === 0) return [0, 0]
  const effectiveHeight = viewportHeight > 0 ? viewportHeight : FALLBACK_VIEWPORT_PX
  const maxScroll = Math.max(0, contentHeight - effectiveHeight)
  const viewTop = Math.min(Math.max(0, scrollTop), maxScroll)
  const viewBottom = viewTop + effectiveHeight

  let lo = 0
  let hi = count
  while (lo < hi) {
    const mid = (lo + hi) >> 1
    if (boxes[mid].top + boxes[mid].height <= viewTop) lo = mid + 1
    else hi = mid
  }
  const firstVisible = lo

  lo = firstVisible
  hi = count
  while (lo < hi) {
    const mid = (lo + hi) >> 1
    if (boxes[mid].top < viewBottom) lo = mid + 1
    else hi = mid
  }
  const lastVisible = lo

  const start = Math.max(0, firstVisible - OVERSCAN_ROWS)
  const end = Math.min(count, Math.max(start, lastVisible) + OVERSCAN_ROWS)
  return [start, end]
}

type Drag = {
  docId: DocInfo['id']
  revision: DocInfo['revision']
  pointerId: number
  page: number
  startX: number
  startY: number
  pages: number[]
  dragging: boolean
  dropBefore: number | null
}

export default function Thumbnails({
  doc,
  currentPage,
  selected,
  onSelect,
  onSelectionChange,
  onMove,
  canEditPages,
  onRotate,
  onAdd,
  onContextMenu,
  onDelete,
  externalDropBefore,
}: Props) {
  const currentRef = useRef<HTMLButtonElement>(null)
  const anchor = useRef<number | null>(null)
  const emitted = useRef<number[] | null>(null) // the last selection we reported
  const navRef = useRef<HTMLElement>(null)
  const drag = useRef<Drag | null>(null)
  const swallowPointerClick = useRef(false)
  const [dragging, setDragging] = useState(false)
  const [dropBefore, setDropBefore] = useState<number | null>(null)
  const before = dropBefore ?? externalDropBefore
  const count = doc.pages.length
  const [addMenu, setAddMenu] = useState<{ doc: number; anchor: HTMLButtonElement; x: number; y: number }>()
  const showAddMenu = canEditPages && addMenu?.doc === doc.id ? addMenu : undefined
  const [viewportHeight, setViewportHeight] = useState(0)
  const [scrollState, setScrollState] = useState(() => ({ docId: doc.id, top: 0 }))
  const [pendingFocus, setPendingFocus] = useState<{ page: number; nonce: number } | null>(null)
  const prevDocId = useRef(doc.id)
  const scrolledCurrent = useRef<{ page: number; hadRealViewport: boolean } | null>(null)
  const pendingScrollIntoView = useRef(false)

  const { boxes, contentHeight } = useMemo(() => {
    const list: ThumbBox[] = []
    let top = STRIP_PAD_PX
    for (let i = 0; i < doc.pages.length; i++) {
      const p = doc.pages[i]
      // Display size in CSS px: longest side is THUMB_CSS_PX; reserved up front so layout does not shift.
      const k = THUMB_CSS_PX / Math.max(1, p.widthPt, p.heightPt)
      const w = Math.max(1, Math.round(p.widthPt * k))
      const h = Math.max(1, Math.round(p.heightPt * k))
      const height = h + ROW_CHROME_PX
      list.push({ top, height, w, h })
      top += height + ROW_GAP_PX
    }
    const total = list.length > 0 ? top - ROW_GAP_PX + STRIP_PAD_PX : STRIP_PAD_PX * 2
    return { boxes: list, contentHeight: total }
  }, [doc.pages])

  const activeScrollTop = scrollState.docId === doc.id ? scrollState.top : 0
  const [start, end] = computeWindow(boxes, contentHeight, activeScrollTop, viewportHeight)
  const topSpacerPx = start > 0 ? Math.max(0, boxes[start].top - STRIP_PAD_PX - ROW_GAP_PX) : 0
  const bottomSpacerPx =
    end < count && end > 0
      ? Math.max(
          0,
          boxes[count - 1].top + boxes[count - 1].height - (boxes[end - 1].top + boxes[end - 1].height) - ROW_GAP_PX,
        )
      : 0

  useLayoutEffect(() => {
    const nav = navRef.current
    if (!nav) return
    const measure = () => {
      setViewportHeight(nav.clientHeight)
    }
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(measure)
    ro.observe(nav)
    return () => ro.disconnect()
  }, [])

  useLayoutEffect(() => {
    if (prevDocId.current === doc.id) return
    prevDocId.current = doc.id
    scrolledCurrent.current = null
    pendingScrollIntoView.current = false
    const nav = navRef.current
    if (nav) nav.scrollTop = 0
    setScrollState({ docId: doc.id, top: 0 })
  }, [doc.id])

  const scrollBoxIntoView = useCallback(
    (nav: HTMLElement, pageIdx: number, vpHeight: number) => {
      const box = boxes[pageIdx]
      if (!box) return
      const measured = vpHeight > 0 ? vpHeight : nav.clientHeight
      const effectiveHeight = measured > 0 ? measured : FALLBACK_VIEWPORT_PX
      const curTop = nav.scrollTop
      const boxTop = box.top - STRIP_PAD_PX
      const boxBottom = box.top + box.height + STRIP_PAD_PX
      let targetTop: number | null = null
      if (boxTop < curTop) targetTop = Math.max(0, boxTop)
      else if (boxBottom > curTop + effectiveHeight) targetTop = Math.max(0, boxBottom - effectiveHeight)
      if (targetTop !== null) {
        nav.scrollTop = targetTop
        setScrollState({ docId: doc.id, top: targetTop })
      }
    },
    [boxes, doc.id],
  )

  useLayoutEffect(() => {
    const nav = navRef.current
    if (!nav || !boxes[currentPage]) {
      scrolledCurrent.current = null
      return
    }
    const measured = viewportHeight > 0 ? viewportHeight : nav.clientHeight
    const prev = scrolledCurrent.current
    const needsPageScroll = prev?.page !== currentPage
    const needsViewportResolution = !prev?.hadRealViewport && measured > 0
    if (!needsPageScroll && !needsViewportResolution) return
    scrolledCurrent.current = { page: currentPage, hadRealViewport: measured > 0 }
    pendingScrollIntoView.current = true
    scrollBoxIntoView(nav, currentPage, measured)
  }, [currentPage, boxes, viewportHeight, scrollBoxIntoView])

  useLayoutEffect(() => {
    if (!pendingFocus) return
    const btn = navRef.current?.querySelector<HTMLButtonElement>(`button[data-page="${pendingFocus.page}"]`)
    btn?.focus()
  }, [pendingFocus])

  useEffect(() => {
    if (!pendingScrollIntoView.current) return
    pendingScrollIntoView.current = false
    currentRef.current?.scrollIntoView?.({ block: 'nearest' })
  }, [currentPage, viewportHeight, boxes])

  // A selection set from outside (after a move, a new document) re-anchors at its first page.
  useEffect(() => {
    if (selected !== emitted.current) anchor.current = selected[0] ?? null
  }, [selected])

  const onClick = (e: MouseEvent, page: number) => {
    const a = anchor.current !== null && anchor.current < count ? anchor.current : null
    const mods = { meta: e.metaKey, shift: e.shiftKey }
    const next = nextSelection(selected, page, mods, a)
    anchor.current = next.anchor
    emitted.current = next.selected
    onSelectionChange(next.selected)
    if (!mods.meta && !mods.shift) onSelect(page)
  }

  const endDrag = useCallback((nav: HTMLElement, active: Drag, suppressPointerClick = true) => {
    drag.current = null
    if (!active.dragging) return
    swallowPointerClick.current = suppressPointerClick
    setDragging(false)
    setDropBefore(null)
    if (nav.hasPointerCapture?.(active.pointerId)) nav.releasePointerCapture(active.pointerId)
  }, [])

  useLayoutEffect(() => {
    const active = drag.current
    const nav = navRef.current
    if (active && nav && (!canEditPages || active.docId !== doc.id || active.revision !== doc.revision)) {
      endDrag(nav, active)
    }
  }, [canEditPages, doc.id, doc.revision, endDrag])

  useEffect(() => {
    const onEscape = (e: globalThis.KeyboardEvent) => {
      if (e.key !== 'Escape' || !drag.current || !navRef.current) return
      e.preventDefault()
      e.stopPropagation()
      endDrag(navRef.current, drag.current)
    }
    window.addEventListener('keydown', onEscape, true)
    return () => window.removeEventListener('keydown', onEscape, true)
  }, [endDrag])

  const onPointerDown = (e: PointerEvent, page: number) => {
    if (!canEditPages || e.button !== 0 || drag.current?.dragging) return
    swallowPointerClick.current = false
    drag.current = {
      docId: doc.id,
      revision: doc.revision,
      pointerId: e.pointerId,
      page,
      startX: e.clientX,
      startY: e.clientY,
      pages: selected.includes(page) ? selected : [page],
      dragging: false,
      dropBefore: null,
    }
  }

  const syncWindowToScroll = (nav: HTMLElement) => {
    const nextTop = nav.scrollTop
    const [nextStart, nextEnd] = computeWindow(boxes, contentHeight, nextTop, viewportHeight)
    if (nextStart !== start || nextEnd !== end || scrollState.docId !== doc.id) {
      setScrollState({ docId: doc.id, top: nextTop })
    }
  }

  const onPointerMove = (e: PointerEvent<HTMLElement>) => {
    const active = drag.current
    if (!active || active.pointerId !== e.pointerId) return
    const nav = e.currentTarget
    if (!active.dragging) {
      if (Math.hypot(e.clientX - active.startX, e.clientY - active.startY) < DRAG_THRESHOLD_PX) return
      active.dragging = true
      nav.setPointerCapture?.(e.pointerId)
      setDragging(true)
    }

    const { top, bottom, left, right } = nav.getBoundingClientRect()
    if (e.clientX >= left && e.clientX <= right) {
      if (Math.abs(e.clientY - top) <= SCROLL_EDGE_PX) {
        nav.scrollTop = Math.max(0, nav.scrollTop - SCROLL_STEP_PX)
        syncWindowToScroll(nav)
      } else if (Math.abs(e.clientY - bottom) <= SCROLL_EDGE_PX) {
        nav.scrollTop += SCROLL_STEP_PX
        syncWindowToScroll(nav)
      }
    }
    // Pointerup can arrive before React renders the latest pointermove.
    active.dropBefore = thumbDropIndex(document.elementFromPoint(e.clientX, e.clientY), e.clientY)
    setDropBefore(active.dropBefore)
  }

  const onPointerUp = (e: PointerEvent<HTMLElement>) => {
    const active = drag.current
    if (!active || active.pointerId !== e.pointerId) return
    endDrag(e.currentTarget, active)
    const { pages, dropBefore } = active
    if (!active.dragging || dropBefore === null) return

    const to = moveDestination(pages, dropBefore)
    if (!isNoopMove(pages, to)) onMove(pages, to)
  }

  const onPointerCancel = (e: PointerEvent<HTMLElement>) => {
    const active = drag.current
    if (active?.pointerId !== e.pointerId) return
    // A canceled pointer sequence cannot produce a click.
    endDrag(e.currentTarget, active, e.type !== 'pointercancel')
  }

  const onKeyDown = (e: KeyboardEvent) => {
    if (showAddMenu) return
    if (canEditPages && (e.key === 'Delete' || e.key === 'Backspace') && selected.length > 0) {
      e.preventDefault()
      onDelete()
      return
    }
    if (count === 0) return
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp' && e.key !== 'Home' && e.key !== 'End') return
    const nav = navRef.current
    if (!nav) return
    const activeAttr = nav.contains(document.activeElement) ? document.activeElement?.getAttribute('data-page') : null
    const parsedActive = activeAttr !== null && activeAttr !== undefined ? Number(activeAttr) : NaN
    const activePage = Number.isInteger(parsedActive) && parsedActive >= 0 && parsedActive < count
      ? parsedActive
      : Math.min(Math.max(0, currentPage), count - 1)
    let target = activePage
    if (e.key === 'ArrowDown') target = Math.min(count - 1, activePage + 1)
    else if (e.key === 'ArrowUp') target = Math.max(0, activePage - 1)
    else if (e.key === 'Home') target = 0
    else if (e.key === 'End') target = count - 1
    e.preventDefault()
    scrollBoxIntoView(nav, target, viewportHeight)
    setPendingFocus((prev) => ({ page: target, nonce: (prev?.nonce ?? 0) + 1 }))
  }

  return (
    <nav
      ref={navRef}
      className={`thumbnails${canEditPages ? ' thumbnails-editable' : ''}${dragging ? ' thumb-dragging' : ''}`}
      data-count={count}
      aria-label="Page thumbnails"
      role="listbox"
      aria-multiselectable="true"
      tabIndex={-1}
      onScroll={(e) => syncWindowToScroll(e.currentTarget)}
      onKeyDown={onKeyDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerCancel}
      onLostPointerCapture={onPointerCancel}
      onPointerLeave={(e) => {
        if (!drag.current?.dragging) onPointerCancel(e)
      }}
      onClickCapture={(e) => {
        if (!swallowPointerClick.current || e.detail === 0) return
        swallowPointerClick.current = false
        e.preventDefault()
        e.stopPropagation()
      }}
    >
      {topSpacerPx > 0 && <div className="thumbnail-spacer" aria-hidden="true" style={{ height: topSpacerPx, flexShrink: 0, pointerEvents: 'none' }} />}
      {doc.pages.slice(start, end).map((p) => {
        const box = boxes[p.index]
        const w = box.w
        const h = box.h
        const pageRev = pageRevision(doc, p.index)
        const isSelected = selected.includes(p.index)
        const cls = ['thumb']
        if (p.index === currentPage) cls.push('thumb-current')
        if (isSelected) cls.push('thumb-selected')
        if (before === p.index) cls.push('thumb-drop-before')
        if (before === count && p.index === count - 1) cls.push('thumb-drop-after')
        return (
          <div key={p.index} className="thumbnail-row" role="presentation" data-page={p.index}>
            <button
              ref={p.index === currentPage ? currentRef : undefined}
              type="button"
              role="option"
              className={cls.join(' ')}
              style={{ padding: '2px 6px' }}
              aria-label={`Go to page ${p.index + 1}`}
              aria-current={p.index === currentPage ? 'page' : undefined}
              aria-selected={isSelected}
              aria-setsize={count}
              aria-posinset={p.index + 1}
              data-page={p.index}
              onPointerDown={(e) => onPointerDown(e, p.index)}
              onClick={(e) => onClick(e, p.index)}
              onContextMenu={(e) => {
                e.preventDefault()
                onContextMenu(p.index, e.clientX, e.clientY)
              }}
            >
              <img
                key={pageRev}
                src={thumbUrl(doc.id, p.index, Math.round(THUMB_CSS_PX * (window.devicePixelRatio || 1)), pageRev)}
                width={w}
                height={h}
                style={{ aspectRatio: `${p.widthPt} / ${p.heightPt}` }}
                loading="lazy"
                decoding="async"
                draggable={false}
                alt={`Page ${p.index + 1} thumbnail`}
              />
              <span style={{ lineHeight: '18px' }}>{p.index + 1}</span>
            </button>
            {canEditPages && onRotate && (
              <div className="thumbnail-rotation" role="group" aria-label={`Rotate page ${p.index + 1}`}>
                <button type="button" className="icon-btn" title="Rotate Left"
                  aria-label={`Rotate page ${p.index + 1} left`} onClick={() => onRotate(p.index, 'rotateLeft')}>
                  <Icon name="rotate-ccw" />
                </button>
                <button type="button" className="icon-btn" title="Rotate Right"
                  aria-label={`Rotate page ${p.index + 1} right`} onClick={() => onRotate(p.index, 'rotateRight')}>
                  <Icon name="rotate-cw" />
                </button>
              </div>
            )}
          </div>
        )
      })}
      {bottomSpacerPx > 0 && <div className="thumbnail-spacer" aria-hidden="true" style={{ height: bottomSpacerPx, flexShrink: 0, pointerEvents: 'none' }} />}
      <button type="button" className="icon-btn thumbnail-add"
        disabled={!canEditPages || !onAdd} title="Add Pages" aria-label="Add Pages"
        aria-haspopup="menu" aria-expanded={!!showAddMenu}
        onClick={(event) => {
          if (showAddMenu) { setAddMenu(undefined); return }
          const anchor = event.currentTarget
          const { left, bottom } = anchor.getBoundingClientRect()
          setAddMenu({ doc: doc.id, anchor, x: left, y: bottom })
        }}>
        <Icon name="plus" />
      </button>
      {showAddMenu && <MenuPopup {...showAddMenu} label="Add Pages" items={[
        { id: 'insertBlankAfter', label: 'Add Blank Page' },
        { id: 'insertFromFile', label: 'Add Pages from PDF…' },
      ]} onClose={() => setAddMenu(undefined)} onSelect={(id) => {
        setAddMenu(undefined)
        if (id === 'insertBlankAfter' || id === 'insertFromFile') onAdd?.(id)
      }} />}
    </nav>
  )
}
