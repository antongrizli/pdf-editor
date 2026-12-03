import { describe, expect, test } from 'vitest'
import type { PageInfo } from '../api/types'
import { RENDER_TILE_PX, WHOLE_PAGE_TILE_MAX_PX } from '../api/tiles'
import { PAGE_GAP_CSS, PT_TO_CSS, fitWidthZoom, layoutPages, pageAtOffset, pagePixelSize, visibleTiles } from './layout'

const pages: PageInfo[] = [
  { index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 },
  { index: 1, widthPt: 842, heightPt: 595, rotationDeg: 0 },
]

describe('layout', () => {
  test('stacks pages vertically with gap and centers horizontally', () => {
    const b = layoutPages(pages, 1, 1200)
    expect(b[0]).toEqual({ index: 0, top: PAGE_GAP_CSS, left: (1200 - 816) / 2, width: 816, height: 1056 })
    expect(b[1].top).toBe(PAGE_GAP_CSS + 1056 + PAGE_GAP_CSS)
  })
  test('narrow container pins pages to the gap instead of negative left', () => {
    expect(layoutPages(pages, 2, 500)[0].left).toBe(PAGE_GAP_CSS)
  })
  test('zero-sized viewport emits no tiles', () => {
    const b = layoutPages(pages, 1, 1200)
    expect(visibleTiles(b, pages, 500, 0, 0, 1200, 1, 1)).toEqual([])
    expect(visibleTiles(b, pages, 500, 800, 0, 0, 1, 1)).toEqual([])
  })
  test('whole-page tile emitted when pixel size fits within WHOLE_PAGE_TILE_MAX_PX', () => {
    const one = [pages[0]]
    const b = layoutPages(one, 1, 1200)
    const tiles = visibleTiles(b, one, 0, 800, 0, 1200, 1, 1)
    expect(tiles).toHaveLength(1)
    expect(tiles[0]).toEqual({
      page: 0,
      scaleMilli: 1333,
      x: 0,
      y: 0,
      w: 816,
      h: 1056,
      visible: true,
    })
    expect(tiles[0].w).toBeLessThanOrEqual(WHOLE_PAGE_TILE_MAX_PX)
    expect(tiles[0].h).toBeLessThanOrEqual(WHOLE_PAGE_TILE_MAX_PX)
  })
  test('visible tiles cover only the viewport, clipped at page edges', () => {
    const b = layoutPages(pages, 1, 1200)
    // viewHeight 300 → window [-300, 600] CSS px; page 1 starts at 1088, so only page 0 qualifies
    const tiles = visibleTiles(b, pages, 0, 300, 0, 3000, 1, 2) // dpr 2 → scaleMilli 2667, page 0 is 1633 x 2113 device px (> 1600)
    expect(new Set(tiles.map((t) => t.page))).toEqual(new Set([0]))
    expect(tiles.every((t) => t.scaleMilli === 2667)).toBe(true)
    expect(Math.max(...tiles.map((t) => t.x + t.w))).toBe(1633) // last column clipped to page width
    expect(Math.max(...tiles.map((t) => t.y))).toBe(1024) // window ends 584 CSS px into page = 1168 device px → rows 0, 1024
  })
  test('zoom 8 dpr 2: only tile columns inside [scrollLeft - 1vw, scrollLeft + 2vw] are returned', () => {
    const one = [pages[0]]
    const b = layoutPages(one, 8, 1000) // page 6528 css px wide, pinned at left = 16
    const scrollLeft = 3000
    const vw = 1000
    const tiles = visibleTiles(b, one, 0, 800, scrollLeft, vw, 8, 2)
    const { pxW } = pagePixelSize(one[0], tiles[0].scaleMilli)
    const xs = [...new Set(tiles.map((t) => t.x))]
    const lo = (scrollLeft - vw - b[0].left) * 2
    const hi = (scrollLeft + 2 * vw - b[0].left) * 2
    expect(xs.length).toBeGreaterThan(1)
    for (const x of xs) {
      expect(x + RENDER_TILE_PX).toBeGreaterThan(lo) // tile intersects the window
      expect(x).toBeLessThan(hi)
    }
    // Every column in the window is present (no gaps) and nothing outside it.
    const expected: number[] = []
    for (let x = 0; x < pxW; x += RENDER_TILE_PX) if (x + RENDER_TILE_PX > lo && x < hi) expected.push(x)
    expect(xs.sort((p, q) => p - q)).toEqual(expected)
  })
  test('scrollLeft 0 on a narrow container returns the same tiles as a wide viewport for small pages', () => {
    const b = layoutPages(pages, 1, 1200)
    // page 0 is 1632 device px wide; window [-1200, 2400] css px covers it fully either way
    expect(visibleTiles(b, pages, 0, 300, 0, 1200, 1, 2)).toEqual(visibleTiles(b, pages, 0, 300, 0, 3000, 1, 2))
  })
  test('tile count for a Letter page at zoom 8 dpr 2 uses RENDER_TILE_PX and is bounded', () => {
    const one = [pages[0]]
    const b = layoutPages(one, 8, 1200)
    // viewport 1200x800 css px, scrolled into the middle of the page
    const tiles = visibleTiles(b, one, 2000, 800, 3000, 1200, 8, 2)
    // rows: css window [1200, 3600) minus top 16 = [2368, 7168) device px -> y 2048..6144 = 5 rows
    // cols: css window [1800, 5400) minus left 16 = [3568, 10768) device px -> x 3072..10240 = 8 cols
    expect(tiles.length).toBe(5 * 8)
    expect(tiles.length).toBeLessThanOrEqual(260)
  })
  test('viewport-first ordering places all visible tiles strictly before prefetch tiles', () => {
    const fourPages: PageInfo[] = [0, 1, 2, 3].map((index) => ({
      index,
      widthPt: 612,
      heightPt: 792,
      rotationDeg: 0,
    }))
    const b = layoutPages(fourPages, 1, 1200)
    // Page 0: [16, 1072], Page 1: [1088, 2144], Page 2: [2160, 3216], Page 3: [3232, 4288]
    // Viewport [1500, 2000] intersects ONLY Page 1; prefetch [1000, 2500] hits Page 0 (prefetch), Page 1 (visible), Page 2 (prefetch).
    const tiles = visibleTiles(b, fourPages, 1500, 500, 0, 1200, 1, 1)
    expect(tiles.map((t) => ({ page: t.page, visible: t.visible }))).toEqual([
      { page: 1, visible: true },
      { page: 0, visible: false },
      { page: 2, visible: false },
    ])

    // Also verify high-zoom intra-page partitioning (visible tiles before prefetch tiles).
    const bHi = layoutPages(fourPages, 8, 1200)
    const hiTiles = visibleTiles([bHi[0]], fourPages, 2000, 800, 3000, 1200, 8, 2)
    const firstPrefetchIdx = hiTiles.findIndex((t) => !t.visible)
    expect(firstPrefetchIdx).toBeGreaterThan(0)
    expect(hiTiles.slice(0, firstPrefetchIdx).every((t) => t.visible === true)).toBe(true)
    expect(hiTiles.slice(firstPrefetchIdx).every((t) => t.visible === false)).toBe(true)
  })
  test('last tile column/row never extends past the page pixel size Rust computes', () => {
    for (const zoom of [0.37, 1, 1.2345, fitWidthZoom(pages, 777), 3.3]) {
      for (const dpr of [1, 2, 1.5]) {
        const b = layoutPages(pages, zoom, 1200)
        const tiles = visibleTiles(b, pages, 0, 100000, 0, 100000, zoom, dpr)
        for (const t of tiles) {
          const { pxW, pxH } = pagePixelSize(pages[t.page], t.scaleMilli)
          expect(t.x + t.w).toBeLessThanOrEqual(pxW)
          expect(t.y + t.h).toBeLessThanOrEqual(pxH)
          expect(t.x).toBeLessThan(pxW)
          expect(t.y).toBeLessThan(pxH)
        }
        // pixel size matches ceil(pt * scaleMilli / 1000), the value Rust parses
        const t0 = tiles[0]
        expect(pagePixelSize(pages[0], t0.scaleMilli).pxW).toBe(Math.ceil((612 * t0.scaleMilli) / 1000))
      }
    }
  })
  test('pageAtOffset and fitWidthZoom', () => {
    const b = layoutPages(pages, 1, 1200)
    expect(pageAtOffset(b, 0)).toBe(0)
    expect(pageAtOffset(b, b[1].top + 10)).toBe(1)
    expect(fitWidthZoom(pages, 1000)).toBeCloseTo((1000 - 2 * PAGE_GAP_CSS) / (842 * PT_TO_CSS))
  })
})
