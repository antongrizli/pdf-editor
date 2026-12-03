import { RENDER_TILE_PX, WHOLE_PAGE_TILE_MAX_PX } from '../api/tiles'
import type { PageInfo } from '../api/types'

export const PT_TO_CSS = 96 / 72
export const PAGE_GAP_CSS = 16

/** Page rectangle in CSS px, relative to the scroll content origin. */
export interface PageBox {
  index: number
  top: number
  left: number
  width: number
  height: number
}
/** A tile of one page at a given scale; x/y/w/h are device px. */
export interface TileKey {
  page: number
  scaleMilli: number
  x: number
  y: number
  w: number
  h: number
  visible?: boolean
}

export function layoutPages(pages: PageInfo[], zoom: number, containerWidth: number): PageBox[] {
  let top = PAGE_GAP_CSS
  return pages.map((p) => {
    const width = p.widthPt * PT_TO_CSS * zoom
    const height = p.heightPt * PT_TO_CSS * zoom
    const box = { index: p.index, top, left: Math.max(PAGE_GAP_CSS, (containerWidth - width) / 2), width, height }
    top += height + PAGE_GAP_CSS
    return box
  })
}

/**
 * Tiles intersecting the prefetch window: vertically [viewTop - 1 viewport, viewTop + 2 viewports],
 * horizontally [viewLeft - 1 viewport width, viewLeft + 2 viewport widths] (scroll-container CSS px).
 */
export function visibleTiles(
  boxes: PageBox[],
  pages: PageInfo[],
  viewTop: number,
  viewHeight: number,
  viewLeft: number,
  viewWidth: number,
  zoom: number,
  dpr: number,
): TileKey[] {
  if (viewHeight <= 0 || viewWidth <= 0) return []
  const winTop = viewTop - viewHeight
  const winBottom = viewTop + 2 * viewHeight
  const winLeft = viewLeft - viewWidth
  const winRight = viewLeft + 2 * viewWidth
  const visTop = viewTop
  const visBottom = viewTop + viewHeight
  const visLeft = viewLeft
  const visRight = viewLeft + viewWidth
  // Same value Rust parses (scaleMilli / 1000), so page pixel sizes agree exactly.
  const scaleMilli = Math.round(zoom * PT_TO_CSS * dpr * 1000)
  const viewportTiles: TileKey[] = []
  const prefetchTiles: TileKey[] = []
  for (const box of boxes) {
    if (box.top + box.height <= winTop || box.top >= winBottom) continue
    if (box.left + box.width <= winLeft || box.left >= winRight) continue
    const pageInfo = pages[box.index]
    if (!pageInfo) continue
    const { pxW, pxH } = pagePixelSize(pageInfo, scaleMilli)
    if (pxW <= 0 || pxH <= 0) continue

    if (pxW <= WHOLE_PAGE_TILE_MAX_PX && pxH <= WHOLE_PAGE_TILE_MAX_PX) {
      const visible =
        box.top + box.height > visTop &&
        box.top < visBottom &&
        box.left + box.width > visLeft &&
        box.left < visRight
      const tile: TileKey = { page: box.index, scaleMilli, x: 0, y: 0, w: pxW, h: pxH, visible }
      if (visible) viewportTiles.push(tile)
      else prefetchTiles.push(tile)
      continue
    }

    // Window in device px relative to the page's top-left corner.
    const yMin = Math.max(0, (winTop - box.top) * dpr)
    const yMax = Math.min(pxH, (winBottom - box.top) * dpr)
    const xMin = Math.max(0, (winLeft - box.left) * dpr)
    const xMax = Math.min(pxW, (winRight - box.left) * dpr)
    for (let y = Math.floor(yMin / RENDER_TILE_PX) * RENDER_TILE_PX; y < yMax; y += RENDER_TILE_PX) {
      const h = Math.min(RENDER_TILE_PX, pxH - y)
      const tileTop = box.top + y / dpr
      const tileBottom = box.top + (y + h) / dpr
      const yVisible = tileBottom > visTop && tileTop < visBottom
      for (let x = Math.floor(xMin / RENDER_TILE_PX) * RENDER_TILE_PX; x < xMax; x += RENDER_TILE_PX) {
        const w = Math.min(RENDER_TILE_PX, pxW - x)
        const tileLeft = box.left + x / dpr
        const tileRight = box.left + (x + w) / dpr
        const visible = yVisible && tileRight > visLeft && tileLeft < visRight
        const tile: TileKey = { page: box.index, scaleMilli, x, y, w, h, visible }
        if (visible) viewportTiles.push(tile)
        else prefetchTiles.push(tile)
      }
    }
  }
  return [...viewportTiles, ...prefetchTiles]
}

/** Page size in device px as Rust computes it: ceil(pt * scaleMilli / 1000). */
export function pagePixelSize(p: PageInfo, scaleMilli: number): { pxW: number; pxH: number } {
  const scale = scaleMilli / 1000
  return { pxW: Math.ceil(p.widthPt * scale), pxH: Math.ceil(p.heightPt * scale) }
}

/** Index of the page at the top of the viewport (last page whose top is at or above it). */
export function pageAtOffset(boxes: PageBox[], scrollTop: number): number {
  let current = 0
  for (const b of boxes) {
    if (b.top <= scrollTop) current = b.index
    else break
  }
  return current
}

export function fitWidthZoom(pages: PageInfo[], containerWidth: number): number {
  const widest = Math.max(...pages.map((p) => p.widthPt))
  return (containerWidth - 2 * PAGE_GAP_CSS) / (widest * PT_TO_CSS)
}
