import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import type { ComponentProps } from 'react'
import { afterEach, beforeEach, describe, expect, it, test, vi } from 'vitest'
import { TILE_PX, thumbUrl, tileBase, tileUrl } from '../api/tiles'
import { CompareView } from '../compress/CompareView'
import PrintSheet, { printScale } from '../print/PrintSheet'
import PageView from '../viewer/PageView'
import Thumbnails from '../viewer/Thumbnails'
import { layoutPages, pageAtOffset, pagePixelSize, PT_TO_CSS, visibleTiles } from '../viewer/layout'

import {
  installDomViewportMocks,
  installPointerMocks,
  makeDocInfo,
  makePages,
  parseTileOrThumbSrc,
  type ViewportMockController,
} from './e2e_helpers'

const POST_M3 = import.meta.env.E2E_POST_M3 === '1'

const noop = () => {}
const thumbHandlers: Pick<
  ComponentProps<typeof Thumbnails>,
  'canEditPages' | 'onSelect' | 'onSelectionChange' | 'onMove' | 'onRotate' | 'onAdd' | 'onContextMenu' | 'onDelete'
> = {
  canEditPages: true,
  onSelect: noop,
  onSelectionChange: noop,
  onMove: noop,
  onRotate: noop,
  onAdd: noop,
  onContextMenu: noop,
  onDelete: noop,
}

let viewport: ViewportMockController

beforeEach(() => {
  viewport = installDomViewportMocks({ width: 1200, height: 800, dpr: 1 })
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  viewport.restore()
  vi.restoreAllMocks()
})

// ============================================================================
// F4: Client & Backend Tile Caching (URL formatting, cache keys, bounds)
// ============================================================================

describe('F4 Tier 1 — Tile & thumbnail cache key URLs and component rendering', () => {
  test('F4-T1-1: PageView emits valid pdftile URLs within pagePixelSize bounds', () => {
    const doc = makeDocInfo({ id: 5, revision: 3, pages: makePages(3) })
    render(<PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />)
    const imgs = screen.getAllByRole('img')
    expect(imgs.length).toBeGreaterThan(0)
    const boxes = layoutPages(doc.pages, 1, 1200)
    const expected = visibleTiles(boxes, doc.pages, 0, 800, 0, 1200, 1, 1)
    expect(imgs).toHaveLength(expected.length)

    imgs.forEach((img) => {
      const parsed = parseTileOrThumbSrc(img.getAttribute('src'))
      expect(parsed?.kind).toBe('tile')
      if (parsed?.kind === 'tile') {
        expect(parsed.doc).toBe(5)
        expect(parsed.rev).toBe(3)
        const { pxW, pxH } = pagePixelSize(doc.pages[parsed.page], parsed.scaleMilli)
        expect(parsed.x + parsed.w).toBeLessThanOrEqual(pxW)
        expect(parsed.y + parsed.h).toBeLessThanOrEqual(pxH)
      }
    })
  })

  test('F4-T1-2: Thumbnails emits valid dpr-scaled thumb URLs with aspect-ratio boxes', () => {
    viewport.restore()
    viewport = installDomViewportMocks({ width: 200, height: 800, dpr: 2 })
    const doc = makeDocInfo({
      id: 9,
      revision: 4,
      pages: [
        { index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 },
        { index: 1, widthPt: 842, heightPt: 595, rotationDeg: 0 },
      ],
    })
    render(<Thumbnails doc={doc} currentPage={0} selected={[]} {...thumbHandlers} />)
    const imgs = screen.getAllByRole('img')
    expect(imgs).toHaveLength(2)

    const p0 = parseTileOrThumbSrc(imgs[0].getAttribute('src'))
    const p1 = parseTileOrThumbSrc(imgs[1].getAttribute('src'))
    expect(p0).toMatchObject({ kind: 'thumb', doc: 9, page: 0, maxPx: 320, rev: 4 })
    expect(p1).toMatchObject({ kind: 'thumb', doc: 9, page: 1, maxPx: 320, rev: 4 })
    expect(imgs[0]).toHaveAttribute('width', '124')
    expect(imgs[0]).toHaveAttribute('height', '160')
    expect(imgs[1]).toHaveAttribute('width', '160')
    expect(imgs[1]).toHaveAttribute('height', '113')
  })

  test('F4-T1-3: CompareView emits consistent doc IDs and keeps stable URLs for same tile window', () => {
    const original = makeDocInfo({ id: 7, revision: 4, pages: makePages(3) })
    const compressed = makeDocInfo({ id: 19, path: null, revision: 6, pages: makePages(3) })
    render(
      <CompareView original={original} compressed={compressed} zoom={1} page={1} onPage={noop} />,
    )
    const origRegion = screen.getByRole('region', { name: 'Original' })
    const compRegion = screen.getByRole('region', { name: 'Compressed' })
    const origSrcsBefore = within(origRegion)
      .getAllByRole('img')
      .map((i) => i.getAttribute('src')!)
    const compSrcsBefore = within(compRegion)
      .getAllByRole('img')
      .map((i) => i.getAttribute('src')!)

    origSrcsBefore.forEach((s) => {
      const p = parseTileOrThumbSrc(s)
      expect(p).toMatchObject({ kind: 'tile', doc: 7, page: 1, rev: 4 })
    })
    compSrcsBefore.forEach((s) => {
      const p = parseTileOrThumbSrc(s)
      expect(p?.kind).toBe('tile')
      if (p?.kind === 'tile') {
        expect(p.doc).toBe(19)
        expect(p.page).toBe(1)
      }
    })

    const container = screen.getByRole('region', { name: 'Page comparison' })
    container.scrollTop = 10
    fireEvent.scroll(container)
    const origSrcsAfter = within(origRegion)
      .getAllByRole('img')
      .map((i) => i.getAttribute('src')!)
    expect(origSrcsAfter).toEqual(origSrcsBefore)
  })

  test('F4-T1-4: PrintSheet renders whole-page tile URLs and fires onReady once all load', () => {
    const doc = makeDocInfo({ id: 12, revision: 5, pages: makePages(3) })
    const onReady = vi.fn()
    const onPageError = vi.fn()
    const { container } = render(
      <PrintSheet doc={doc} onReady={onReady} onPageError={onPageError} />,
    )
    const imgs = [...container.querySelectorAll('img')]
    expect(imgs).toHaveLength(3)
    imgs.forEach((img, idx) => {
      const parsed = parseTileOrThumbSrc(img.getAttribute('src'))
      expect(parsed).toMatchObject({
        kind: 'tile',
        doc: 12,
        page: idx,
        scaleMilli: 2000,
        x: 0,
        y: 0,
        w: 1224,
        h: 1584,
        rev: 5,
      })
    })
    fireEvent.load(imgs[0])
    fireEvent.load(imgs[1])
    expect(onReady).not.toHaveBeenCalled()
    fireEvent.load(imgs[2])
    expect(onReady).toHaveBeenCalledOnce()
    expect(onPageError).not.toHaveBeenCalled()
  })

  test('F4-T1-5: tileBase, tileUrl, and thumbUrl deterministically encode platform and cache keys', () => {
    expect(tileBase('Mozilla/5.0 (Windows NT 10.0; Win64; x64)')).toBe('http://pdftile.localhost')
    expect(tileBase('Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)')).toBe('pdftile://localhost')
    const key = { page: 2, scaleMilli: 1500, x: 512, y: 0, w: TILE_PX, h: 256 }
    expect(tileUrl(42, key, 8, 'pdftile://localhost')).toMatch(
      /^pdftile:\/\/localhost\/tile\/42\/2\/1500\/512\/0\/512\/256\.(png|bmp)\?r=8/,
    )
    expect(thumbUrl(42, 2, 320, 8, 'http://pdftile.localhost')).toMatch(
      /^http:\/\/pdftile\.localhost\/thumb\/42\/2\/320\.(png|bmp)\?r=8(?:&prio=thumb)?$/,
    )
  })
})

describe('F4 Tier 2 — Boundary & edge cases for tile/thumbnail rendering', () => {
  test('F4-T2-1: PageView zero viewport emits 0 tiles cleanly and recovers on resize', () => {
    viewport.setViewport(0, 0)
    const doc = makeDocInfo({ pages: makePages(2) })
    render(<PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />)
    expect(screen.queryAllByRole('img')).toHaveLength(0)

    act(() => {
      viewport.setViewport(1200, 800)
      viewport.triggerResize()
    })
    expect(screen.getAllByRole('img').length).toBeGreaterThan(0)
  })

  test('F4-T2-2: PageView with empty pages renders 0px spacer and 0 tiles', () => {
    const doc = makeDocInfo({ pages: [] })
    const { container } = render(
      <PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    const spacer = container.querySelector('.pageview-spacer') as HTMLElement
    expect(spacer).toHaveStyle({ height: '0px' })
    expect(screen.queryAllByRole('img')).toHaveLength(0)
  })

  test('F4-T2-3: PrintSheet clamps oversized page to <=2048px and reports error once', () => {
    const scale = printScale(2000, 3000)
    expect(Math.ceil(2000 * scale)).toBeLessThanOrEqual(2048)
    expect(Math.ceil(3000 * scale)).toBeLessThanOrEqual(2048)

    const doc = makeDocInfo({
      pages: [
        { index: 0, widthPt: 2000, heightPt: 3000, rotationDeg: 0 },
        { index: 1, widthPt: 612, heightPt: 792, rotationDeg: 0 },
      ],
    })
    const onReady = vi.fn()
    const onPageError = vi.fn()
    const { container } = render(
      <PrintSheet doc={doc} onReady={onReady} onPageError={onPageError} />,
    )
    const imgs = [...container.querySelectorAll('img')]
    const parsed0 = parseTileOrThumbSrc(imgs[0].getAttribute('src'))
    expect(parsed0?.kind).toBe('tile')
    if (parsed0?.kind === 'tile') {
      expect(parsed0.w).toBeLessThanOrEqual(2048)
      expect(parsed0.h).toBeLessThanOrEqual(2048)
    }

    fireEvent.error(imgs[0])
    fireEvent.load(imgs[1])
    fireEvent.error(imgs[1])
    expect(onPageError).toHaveBeenCalledExactlyOnceWith(0)
    expect(onReady).not.toHaveBeenCalled()
  })

  test('F4-T2-4: CompareView clamps out-of-range page and shows progress without compressed tiles', () => {
    const original = makeDocInfo({ pages: makePages(3) })
    const { rerender } = render(
      <CompareView
        original={original}
        compressed={null}
        zoom={1}
        page={-5}
        onPage={noop}
        progressText="Compressing..."
      />,
    )
    expect(screen.getByText('1 / 3')).toBeInTheDocument()
    const comp = screen.getByRole('region', { name: 'Compressed' })
    expect(within(comp).queryAllByRole('img')).toHaveLength(0)
    expect(within(comp).getByText('Compressing...')).toBeInTheDocument()

    rerender(
      <CompareView original={original} compressed={null} zoom={1} page={999} onPage={noop} />,
    )
    expect(screen.getByText('3 / 3')).toBeInTheDocument()
  })

  test('F4-T2-5: PageView fractional dpr and zoom never exceed pagePixelSize bounds', () => {
    viewport.restore()
    viewport = installDomViewportMocks({ width: 1200, height: 800, dpr: 1.5 })
    const doc = makeDocInfo({
      pages: [{ index: 0, widthPt: 612.3, heightPt: 791.7, rotationDeg: 0 }],
    })
    for (const zoom of [0.37, 1.2345]) {
      const { unmount } = render(
        <PageView doc={doc} zoom={zoom} hits={[]} activeHit={0} onPageChange={noop} />,
      )
      const imgs = screen.getAllByRole('img')
      expect(imgs.length).toBeGreaterThan(0)
      imgs.forEach((img) => {
        const p = parseTileOrThumbSrc(img.getAttribute('src'))
        expect(p?.kind).toBe('tile')
        if (p?.kind === 'tile') {
          const { pxW, pxH } = pagePixelSize(doc.pages[0], p.scaleMilli)
          expect(p.w).toBeGreaterThan(0)
          expect(p.h).toBeGreaterThan(0)
          expect(p.x + p.w).toBeLessThanOrEqual(pxW)
          expect(p.y + p.h).toBeLessThanOrEqual(pxH)
        }
      })
      unmount()
    }
  })
})

// ============================================================================
// F5: Priority Scheduling, Windowing, Zoom/Scroll Settle & Cancellation
// ============================================================================

describe('F5 Tier 1 — Viewport windowing, immediate jumps, zoom & scroll settle', () => {
  test('F5-T1-1: PageView 10-page mount excludes far offscreen pages 5-9', () => {
    const doc = makeDocInfo({ pages: makePages(10) })
    render(<PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />)
    const pages = new Set(
      screen
        .getAllByRole('img')
        .map((img) => parseTileOrThumbSrc(img.getAttribute('src')))
        .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
        .map((p) => p.page),
    )
    expect(pages.has(0)).toBe(true)
    for (const far of [5, 6, 7, 8, 9]) {
      expect(pages.has(far)).toBe(false)
    }
  })

  test('F5-T1-2: PageView programmatic scrollToPage updates visible tiles immediately', () => {
    const doc = makeDocInfo({ pages: makePages(10) })
    const { rerender } = render(
      <PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    rerender(
      <PageView
        doc={doc}
        zoom={1}
        hits={[]}
        activeHit={0}
        scrollToPage={6}
        scrollNonce={1}
        onPageChange={noop}
      />,
    )
    const pages = new Set(
      screen
        .getAllByRole('img')
        .map((img) => parseTileOrThumbSrc(img.getAttribute('src')))
        .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
        .map((p) => p.page),
    )
    expect(pages.has(6)).toBe(true)
    expect(pages.has(0)).toBe(false)
  })

  test('F5-T1-3: PageView zoom sequence preserves viewport center page & fraction and updates scaleMilli', () => {
    const doc = makeDocInfo({ pages: makePages(4) })
    const { rerender } = render(
      <PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    const el = screen.getByTestId('pageview')
    const boxes1 = layoutPages(doc.pages, 1, 1200)
    el.scrollTop = boxes1[1].top + boxes1[1].height * 0.4 - 400
    fireEvent.scroll(el)

    rerender(<PageView doc={doc} zoom={0.5} hits={[]} activeHit={0} onPageChange={noop} />)
    const boxesHalf = layoutPages(doc.pages, 0.5, 1200)
    const centreHalf = el.scrollTop + 400
    expect(pageAtOffset(boxesHalf, centreHalf)).toBe(1)
    expect((centreHalf - boxesHalf[1].top) / boxesHalf[1].height).toBeCloseTo(0.4, 2)

    rerender(<PageView doc={doc} zoom={2} hits={[]} activeHit={0} onPageChange={noop} />)
    const scaleMillis = screen
      .getAllByRole('img')
      .map((i) => parseTileOrThumbSrc(i.getAttribute('src')))
      .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
      .map((p) => p.scaleMilli)
    expect(scaleMillis.length).toBeGreaterThan(0)
    expect(scaleMillis.every((s) => s === Math.round(2 * PT_TO_CSS * 1000))).toBe(true)
  })

  test('F5-T1-4: PageView fast manual scroll defers re-tiling during 90ms settle window', () => {
    vi.useFakeTimers()
    const doc = makeDocInfo({ pages: makePages(12) })
    render(<PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />)
    const el = screen.getByTestId('pageview')
    const boxes = layoutPages(doc.pages, 1, 1200)

    el.scrollTop = boxes[8].top
    fireEvent.scroll(el)

    // Advance past rAF (20ms), still inside 90ms settle window -> page 8 not tiled yet
    act(() => {
      vi.advanceTimersByTime(20)
    })
    const duringSettle = screen
      .getAllByRole('img')
      .map((i) => parseTileOrThumbSrc(i.getAttribute('src'))?.page)
    expect(duringSettle).not.toContain(8)

    // Advance past 90ms settle -> page 8 tiles commit
    act(() => {
      vi.advanceTimersByTime(100)
    })
    const afterSettle = screen
      .getAllByRole('img')
      .map((i) => parseTileOrThumbSrc(i.getAttribute('src'))?.page)
    expect(afterSettle).toContain(8)
  })

  test('F5-T1-5: CompareView pan and vertical scroll shift visible tiles in both columns', () => {
    const original = makeDocInfo({ id: 7, revision: 1, pages: makePages(2) })
    const compressed = makeDocInfo({ id: 19, revision: 2, pages: makePages(2) })
    render(
      <CompareView original={original} compressed={compressed} zoom={4} page={0} onPage={noop} />,
    )
    const scroller = screen.getByRole('region', { name: 'Page comparison' })
    scroller.scrollLeft = 1000
    scroller.scrollTop = 1200
    fireEvent.scroll(scroller)

    for (const regionName of ['Original', 'Compressed']) {
      const imgs = within(screen.getByRole('region', { name: regionName })).getAllByRole('img')
      const coords = imgs
        .map((i) => parseTileOrThumbSrc(i.getAttribute('src')))
        .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
      expect(coords.some((c) => c.x >= 512)).toBe(true)
      expect(coords.some((c) => c.y >= 512)).toBe(true)
    }
  })
})

describe('F5 Tier 2 — Cancellation, rapid zoom, high zoom culling & drag abort', () => {
  test('F5-T2-1: PageView rapid zoom changes leave only final scaleMilli=1333 tiles', () => {
    const doc = makeDocInfo({ pages: makePages(3) })
    const { rerender } = render(
      <PageView doc={doc} zoom={0.5} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    for (const z of [2.0, 4.0, 1.0]) {
      rerender(<PageView doc={doc} zoom={z} hits={[]} activeHit={0} onPageChange={noop} />)
    }
    const tiles = screen
      .getAllByRole('img')
      .map((i) => parseTileOrThumbSrc(i.getAttribute('src')))
      .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
    expect(tiles.length).toBeGreaterThan(0)
    expect(tiles.every((t) => t.scaleMilli === 1333)).toBe(true)
  })

  test('F5-T2-2: PageView unmounted while fast-scroll settle timer is pending cancels cleanly', () => {
    vi.useFakeTimers()
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {})
    const doc = makeDocInfo({ pages: makePages(12) })
    const { unmount } = render(
      <PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    const el = screen.getByTestId('pageview')
    const boxes = layoutPages(doc.pages, 1, 1200)
    el.scrollTop = boxes[9].top
    fireEvent.scroll(el)
    act(() => {
      vi.advanceTimersByTime(20)
    })
    unmount()
    act(() => {
      vi.advanceTimersByTime(200)
    })
    expect(errorSpy).not.toHaveBeenCalled()
  })

  test('F5-T2-3: PageView high zoom (zoom=8, dpr=2) culls offscreen tiles strictly', () => {
    viewport.restore()
    viewport = installDomViewportMocks({ width: 1200, height: 800, dpr: 2 })
    const doc = makeDocInfo({ pages: makePages(3) })
    render(<PageView doc={doc} zoom={8} hits={[]} activeHit={0} onPageChange={noop} />)
    const imgs = screen.getAllByRole('img')
    expect(imgs.length).toBeGreaterThan(0)
    expect(imgs.length).toBeLessThanOrEqual(260)
  })

  test('F5-T2-4: PageView jumps to offscreen active search hit and tolerates empty rects', () => {
    const doc = makeDocInfo({ pages: makePages(8) })
    const hits = [
      { page: 6, rects: [{ x: 72, y: 120, w: 80, h: 16 }] },
      { page: 7, rects: [] },
    ]
    const { rerender } = render(
      <PageView doc={doc} zoom={1} hits={hits} activeHit={0} onPageChange={noop} />,
    )
    const pagesAfterHit0 = screen
      .getAllByRole('img')
      .map((i) => parseTileOrThumbSrc(i.getAttribute('src'))?.page)
    expect(pagesAfterHit0).toContain(6)

    rerender(<PageView doc={doc} zoom={1} hits={hits} activeHit={1} onPageChange={noop} />)
    const pagesAfterHit1 = screen
      .getAllByRole('img')
      .map((i) => parseTileOrThumbSrc(i.getAttribute('src'))?.page)
    expect(pagesAfterHit1).toContain(7)
  })

  test('F5-T2-5: Thumbnails mid-drag revision or doc.id bump cancels active drag', () => {
    installPointerMocks()
    const onMove = vi.fn()
    const doc = makeDocInfo({ id: 1, revision: 1, pages: makePages(3) })
    const { rerender } = render(
      <Thumbnails doc={doc} currentPage={0} selected={[]} {...thumbHandlers} onMove={onMove} />,
    )
    const nav = screen.getByRole('listbox')
    const options = screen.getAllByRole('option')
    nav.getBoundingClientRect = () => new DOMRect(0, 0, 180, 600)
    options.forEach((opt, i) => {
      opt.getBoundingClientRect = () => new DOMRect(0, i * 200, 160, 200)
    })
    vi.spyOn(document, 'elementFromPoint').mockImplementation(
      (_x, y) => options[Math.min(2, Math.floor(y / 200))] ?? null,
    )

    fireEvent.pointerDown(options[0], { button: 0, pointerId: 1, clientX: 50, clientY: 50 })
    fireEvent.pointerMove(nav, { pointerId: 1, clientX: 50, clientY: 120 })
    expect(nav).toHaveClass('thumb-dragging')

    rerender(
      <Thumbnails
        doc={{ ...doc, revision: 2 }}
        currentPage={0}
        selected={[]}
        {...thumbHandlers}
        onMove={onMove}
      />,
    )
    expect(nav).not.toHaveClass('thumb-dragging')
    fireEvent.pointerUp(nav, { pointerId: 1, clientX: 50, clientY: 320 })
    expect(onMove).not.toHaveBeenCalled()
  })
})

// ============================================================================
// F6: Per-Page Revision Tracking & Thumbnail Virtualization
// ============================================================================

describe('F6 Tier 1 — Revision updates, per-page ?r= & 200-page layout', () => {
  test('F6-T1-1: PageView updates tile ?r= tokens on document revision bump', () => {
    const doc = makeDocInfo({ id: 3, revision: 1, pages: makePages(2) })
    const { rerender } = render(
      <PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    expect(
      screen
        .getAllByRole('img')
        .every((i) => parseTileOrThumbSrc(i.getAttribute('src'))?.rev === 1),
    ).toBe(true)

    rerender(
      <PageView
        doc={{ ...doc, revision: 2 }}
        zoom={1}
        hits={[]}
        activeHit={0}
        onPageChange={noop}
      />,
    )
    expect(
      screen
        .getAllByRole('img')
        .every((i) => parseTileOrThumbSrc(i.getAttribute('src'))?.rev === 2),
    ).toBe(true)
  })

  test('F6-T1-2: Thumbnails updates thumb ?r= tokens on document revision bump', () => {
    const doc = makeDocInfo({ id: 3, revision: 1, pages: makePages(3) })
    const { rerender } = render(
      <Thumbnails doc={doc} currentPage={0} selected={[]} {...thumbHandlers} />,
    )
    expect(
      screen
        .getAllByRole('img')
        .every((i) => parseTileOrThumbSrc(i.getAttribute('src'))?.rev === 1),
    ).toBe(true)

    rerender(
      <Thumbnails
        doc={{ ...doc, revision: 2 }}
        currentPage={0}
        selected={[]}
        {...thumbHandlers}
      />,
    )
    expect(
      screen
        .getAllByRole('img')
        .every((i) => parseTileOrThumbSrc(i.getAttribute('src'))?.rev === 2),
    ).toBe(true)
  })

  test('F6-T1-3: PageView accepts pageRevisions and updates edited page ?r= on bump', () => {
    const doc1 = makeDocInfo({
      id: 4,
      revision: 1,
      pages: makePages(3),
      pageRevisions: [1, 1, 1],
    })
    const { rerender } = render(
      <PageView doc={doc1} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    const doc2 = makeDocInfo({
      id: 4,
      revision: 2,
      pages: doc1.pages,
      pageRevisions: [1, 2, 1],
    })
    rerender(<PageView doc={doc2} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />)

    const parsed = screen
      .getAllByRole('img')
      .map((i) => parseTileOrThumbSrc(i.getAttribute('src')))
      .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
    const p1Revs = parsed.filter((t) => t.page === 1).map((t) => t.rev)
    expect(p1Revs.length).toBeGreaterThan(0)
    expect(p1Revs.every((r) => r === 2)).toBe(true)
  })

  test('F6-T1-4: Thumbnails accepts pageRevisions and updates edited page ?r= on bump', () => {
    const doc1 = makeDocInfo({
      id: 4,
      revision: 1,
      pages: makePages(3),
      pageRevisions: [1, 1, 1],
    })
    const { rerender } = render(
      <Thumbnails doc={doc1} currentPage={0} selected={[]} {...thumbHandlers} />,
    )
    const doc2 = makeDocInfo({
      id: 4,
      revision: 2,
      pages: doc1.pages,
      pageRevisions: [1, 2, 1],
    })
    rerender(<Thumbnails doc={doc2} currentPage={0} selected={[]} {...thumbHandlers} />)

    const parsed = screen
      .getAllByRole('img')
      .map((i) => parseTileOrThumbSrc(i.getAttribute('src')))
      .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'thumb' }> => p?.kind === 'thumb')
    const p1 = parsed.find((t) => t.page === 1)
    expect(p1?.rev).toBe(2)
  })

  test('F6-T1-5: Thumbnails 200-page document mounts cleanly with data-count=200', () => {
    viewport.setViewport(200, 600)
    const doc = makeDocInfo({ id: 20, revision: 1, pages: makePages(200) })
    render(<Thumbnails doc={doc} currentPage={0} selected={[]} {...thumbHandlers} />)
    const nav = screen.getByRole('listbox')
    expect(nav).toHaveAttribute('data-count', '200')
    expect(screen.getByRole('option', { name: 'Go to page 1' })).toBeInTheDocument()
  })
})

describe('F6 Tier 2 — Revision edge cases, empty/zero-height Thumbnails & doc switch', () => {
  test('F6-T2-1: Thumbnails with zero container height renders 3-page options without throwing', () => {
    viewport.setViewport(180, 0)
    const doc = makeDocInfo({ pages: makePages(3) })
    render(<Thumbnails doc={doc} currentPage={0} selected={[]} {...thumbHandlers} />)
    expect(screen.getAllByRole('option')).toHaveLength(3)
  })

  test('F6-T2-2: Thumbnails with empty pages renders data-count=0 and 0 imgs/options', () => {
    const doc = makeDocInfo({ pages: [] })
    render(<Thumbnails doc={doc} currentPage={0} selected={[]} {...thumbHandlers} />)
    expect(screen.getByRole('listbox')).toHaveAttribute('data-count', '0')
    expect(screen.queryAllByRole('option')).toHaveLength(0)
    expect(screen.queryAllByRole('img')).toHaveLength(0)
  })

  test('F6-T2-3: PageView switching doc.id replaces all tile URLs with new doc.id', () => {
    const doc1 = makeDocInfo({ id: 1, revision: 1, pages: makePages(2) })
    const doc2 = makeDocInfo({ id: 2, revision: 1, pages: makePages(2) })
    const { rerender } = render(
      <PageView doc={doc1} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    rerender(<PageView doc={doc2} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />)
    const srcs = screen.getAllByRole('img').map((i) => i.getAttribute('src')!)
    expect(srcs.length).toBeGreaterThan(0)
    expect(srcs.every((s) => s.includes('/tile/2/'))).toBe(true)
    expect(srcs.some((s) => s.includes('/tile/1/'))).toBe(false)
  })

  test('F6-T2-4: Thumbnails mixed and extreme page geometries clamp dimensions >= 1', () => {
    const doc = makeDocInfo({
      pages: [
        { index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 },
        { index: 1, widthPt: 842, heightPt: 595, rotationDeg: 0 },
        { index: 2, widthPt: 20, heightPt: 20, rotationDeg: 90 },
      ],
    })
    render(<Thumbnails doc={doc} currentPage={0} selected={[]} {...thumbHandlers} />)
    const imgs = screen.getAllByRole('img')
    expect(imgs).toHaveLength(3)
    imgs.forEach((img, i) => {
      expect(Number(img.getAttribute('width'))).toBeGreaterThanOrEqual(1)
      expect(Number(img.getAttribute('height'))).toBeGreaterThanOrEqual(1)
      expect(parseTileOrThumbSrc(img.getAttribute('src'))).toMatchObject({
        kind: 'thumb',
        page: i,
      })
    })
  })

  test('F6-T2-5: PrintSheet and CompareView accept DocInfoWithPageRevisions and update ?r= on bump', () => {
    const orig1 = makeDocInfo({
      id: 11,
      revision: 1,
      pages: makePages(2),
      pageRevisions: [1, 1],
    })
    const orig2 = makeDocInfo({
      id: 11,
      revision: 2,
      pages: orig1.pages,
      pageRevisions: [2, 1],
    })
    const { container, rerender } = render(
      <PrintSheet doc={orig1} onReady={noop} onPageError={noop} />,
    )
    rerender(<PrintSheet doc={orig2} onReady={noop} onPageError={noop} />)
    const printImgs = [...container.querySelectorAll('img')]
    expect(parseTileOrThumbSrc(printImgs[0].getAttribute('src'))?.rev).toBe(2)

    const { rerender: rerenderCmp } = render(
      <CompareView original={orig1} compressed={null} zoom={1} page={0} onPage={noop} />,
    )
    rerenderCmp(<CompareView original={orig2} compressed={null} zoom={1} page={0} onPage={noop} />)
    const origImgs = within(screen.getByRole('region', { name: 'Original' })).getAllByRole('img')
    expect(origImgs.every((i) => parseTileOrThumbSrc(i.getAttribute('src'))?.rev === 2)).toBe(true)
  })
})

describe('F2 / F5 / F6 Post-M3 Contracts (activated via E2E_POST_M3=1)', () => {
  it.skipIf(!POST_M3)(
    'F2-M3-1: PageView emits whole-page tile below threshold and splits tiles at high zoom',
    () => {
      const doc = makeDocInfo({
        id: 8,
        revision: 1,
        pages: [{ index: 0, widthPt: 500, heightPt: 700, rotationDeg: 0 }],
      })
      const { rerender } = render(
        <PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
      )
      const normalTiles = screen
        .getAllByRole('img')
        .map((img) => parseTileOrThumbSrc(img.getAttribute('src')))
        .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
      expect(normalTiles).toHaveLength(1)
      const { pxW, pxH } = pagePixelSize(doc.pages[0], normalTiles[0].scaleMilli)
      expect(normalTiles[0]).toMatchObject({ x: 0, y: 0, w: pxW, h: pxH })
      expect(pxW).toBeGreaterThan(512)
      expect(pxH).toBeGreaterThan(512)

      rerender(<PageView doc={doc} zoom={4} hits={[]} activeHit={0} onPageChange={noop} />)
      const highZoomTiles = screen
        .getAllByRole('img')
        .map((img) => parseTileOrThumbSrc(img.getAttribute('src')))
        .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
      expect(highZoomTiles.length).toBeGreaterThan(1)
    },
  )

  it.skipIf(!POST_M3)(
    'F5-M3-1: PageView emits monotonic &gen= tokens on zoom and orders viewport tiles before prefetch',
    () => {
      const doc = makeDocInfo({ id: 6, revision: 1, pages: makePages(4) })
      const { rerender } = render(
        <PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
      )
      const initialTiles = screen
        .getAllByRole('img')
        .map((img) => parseTileOrThumbSrc(img.getAttribute('src')))
        .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
      expect(initialTiles.length).toBeGreaterThan(0)
      expect(initialTiles.every((t) => t.gen !== null && t.gen >= 1)).toBe(true)
      const initialGen = initialTiles[0].gen!

      // Viewport is [0, 800] (page 0 top=16, page 1 top=1088).
      // Any tile on page 0 at y=0 is inside the live viewport; page >= 1 tiles are strictly offscreen prefetch.
      const lastVisibleIdx = initialTiles.reduce(
        (acc, t, idx) => (t.page === 0 && t.y === 0 ? idx : acc),
        -1,
      )
      const firstOffscreenPrefetchIdx = initialTiles.findIndex((t) => t.page >= 1)
      expect(lastVisibleIdx).toBeGreaterThanOrEqual(0)
      expect(firstOffscreenPrefetchIdx).toBeGreaterThan(lastVisibleIdx)

      rerender(<PageView doc={doc} zoom={2} hits={[]} activeHit={0} onPageChange={noop} />)
      const zoomedTiles = screen
        .getAllByRole('img')
        .map((img) => parseTileOrThumbSrc(img.getAttribute('src')))
        .filter((p): p is Extract<NonNullable<typeof p>, { kind: 'tile' }> => p?.kind === 'tile')
      expect(zoomedTiles.length).toBeGreaterThan(0)
      expect(zoomedTiles.every((t) => t.gen !== null && t.gen > initialGen)).toBe(true)
    },
  )

  it.skipIf(!POST_M3)(
    'F6-M3-1: PageView selective pageRevisions preserves unaffected page URLs/nodes and remounts edited page',
    () => {
      const doc1 = makeDocInfo({
        id: 4,
        revision: 1,
        pages: makePages(3),
        pageRevisions: [1, 1, 1],
      })
      const { rerender } = render(
        <PageView doc={doc1} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
      )
      const imgsBefore = screen.getAllByRole('img')
      const p0ImgsBefore = imgsBefore.filter(
        (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 0,
      )
      const p1ImgsBefore = imgsBefore.filter(
        (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 1,
      )
      expect(p0ImgsBefore.length).toBeGreaterThan(0)
      expect(p1ImgsBefore.length).toBeGreaterThan(0)

      const doc2 = makeDocInfo({
        id: 4,
        revision: 2,
        pages: doc1.pages,
        pageRevisions: [1, 2, 1],
      })
      rerender(<PageView doc={doc2} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />)

      const allImgsAfter = screen.getAllByRole('img')
      const p0ImgsAfter = allImgsAfter.filter(
        (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 0,
      )
      const p1ImgsAfter = allImgsAfter.filter(
        (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 1,
      )
      expect(p0ImgsAfter).toHaveLength(p0ImgsBefore.length)
      expect(
        p0ImgsAfter.every((img) => parseTileOrThumbSrc(img.getAttribute('src'))?.rev === 1),
      ).toBe(true)
      p0ImgsBefore.forEach((node, idx) => {
        expect(p0ImgsAfter[idx]).toBe(node)
      })
      expect(p1ImgsAfter).toHaveLength(p1ImgsBefore.length)
      expect(
        p1ImgsAfter.every((img) => parseTileOrThumbSrc(img.getAttribute('src'))?.rev === 2),
      ).toBe(true)
      p1ImgsBefore.forEach((node, idx) => {
        expect(p1ImgsAfter[idx]).not.toBe(node)
      })
    },
  )

  it.skipIf(!POST_M3)(
    'F6-M3-2: Thumbnails selective pageRevisions preserves unaffected page URLs and <img> DOM nodes',
    () => {
      const doc1 = makeDocInfo({
        id: 4,
        revision: 1,
        pages: makePages(3),
        pageRevisions: [1, 1, 1],
      })
      const { rerender } = render(
        <Thumbnails doc={doc1} currentPage={0} selected={[]} {...thumbHandlers} />,
      )
      const imgsBefore = screen.getAllByRole('img')
      const p0ImgBefore = imgsBefore.find(
        (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 0,
      )
      const p2ImgBefore = imgsBefore.find(
        (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 2,
      )
      expect(p0ImgBefore).toBeDefined()
      expect(p2ImgBefore).toBeDefined()

      const doc2 = makeDocInfo({
        id: 4,
        revision: 2,
        pages: doc1.pages,
        pageRevisions: [1, 2, 1],
      })
      rerender(<Thumbnails doc={doc2} currentPage={0} selected={[]} {...thumbHandlers} />)

      const imgsAfter = screen.getAllByRole('img')
      const p0ImgAfter = imgsAfter.find(
        (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 0,
      )
      const p1ImgAfter = imgsAfter.find(
        (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 1,
      )
      const p2ImgAfter = imgsAfter.find(
        (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 2,
      )
      expect(parseTileOrThumbSrc(p0ImgAfter?.getAttribute('src') ?? null)?.rev).toBe(1)
      expect(parseTileOrThumbSrc(p1ImgAfter?.getAttribute('src') ?? null)?.rev).toBe(2)
      expect(parseTileOrThumbSrc(p2ImgAfter?.getAttribute('src') ?? null)?.rev).toBe(1)
      expect(p0ImgAfter).toBe(p0ImgBefore)
      expect(p2ImgAfter).toBe(p2ImgBefore)
    },
  )

  it.skipIf(!POST_M3)(
    'F6-M3-3: Thumbnails 200-page document virtualizes DOM nodes and shifts window on scroll',
    () => {
      vi.useFakeTimers()
      viewport.setViewport(200, 600)
      const doc = makeDocInfo({ id: 20, revision: 1, pages: makePages(200) })
      render(<Thumbnails doc={doc} currentPage={0} selected={[]} {...thumbHandlers} />)
      const nav = screen.getByRole('listbox')
      expect(nav).toHaveAttribute('data-count', '200')

      const initialImgs = screen.getAllByRole('img')
      expect(initialImgs.length).toBeGreaterThan(0)
      expect(initialImgs.length).toBeLessThan(200)

      nav.scrollTop = 10000
      fireEvent.scroll(nav)
      act(() => {
        vi.advanceTimersByTime(150)
      })

      const scrolledImgs = screen.getAllByRole('img')
      expect(scrolledImgs.length).toBeGreaterThan(0)
      expect(scrolledImgs.length).toBeLessThan(200)
      const scrolledPages = scrolledImgs.map(
        (i) => parseTileOrThumbSrc(i.getAttribute('src'))?.page ?? -1,
      )
      expect(scrolledPages.some((p) => p > 20)).toBe(true)
    },
  )
})
