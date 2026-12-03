import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeAll, expect, test, vi } from 'vitest'
import type { DocInfo } from '../api/types'
import { layoutPages, PAGE_GAP_CSS, pageAtOffset, PT_TO_CSS } from './layout'
import PageView from './PageView'

const doc3: DocInfo = {
  id: 1,
  path: '/tmp/three_pages.pdf', title: 'three_pages.pdf',
  encrypted: false,
  revision: 0,
  dirty: false,
  canUndo: false,
  canRedo: false,
  pages: [
    { index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 },
    { index: 1, widthPt: 842, heightPt: 595, rotationDeg: 0 },
    { index: 2, widthPt: 792, heightPt: 612, rotationDeg: 90 },
  ],
}

const scrollStore = new WeakMap<object, number>()
const scrollWrites: number[] = []

afterEach(cleanup)

beforeAll(() => {
  Object.defineProperty(HTMLElement.prototype, 'scrollTop', {
    configurable: true,
    get() {
      return scrollStore.get(this) ?? 0
    },
    set(v: number) {
      scrollWrites.push(v)
      scrollStore.set(this, v)
    },
  })
  // jsdom has no layout: fix the scroll container at 1200x800, dpr 1.
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, value: 1200 })
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', { configurable: true, value: 800 })
  vi.stubGlobal('devicePixelRatio', 1)
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  )
})

test('renders tile imgs only for visible region with correct urls', () => {
  render(<PageView doc={doc3} zoom={1} hits={[]} activeHit={0} onPageChange={() => {}} />)
  const srcs = screen.getAllByRole('img').map((i) => i.getAttribute('src'))
  expect(srcs.length).toBeGreaterThan(0)
  expect(srcs.every((s) => s!.startsWith('pdftile://localhost/tile/1/'))).toBe(true)
  expect(srcs.some((s) => s!.includes('/tile/1/2/'))).toBe(false) // page 3 far below viewport
})

test('draws highlight overlay for search hits, active one distinguished', () => {
  const hits = [{ page: 0, rects: [{ x: 72, y: 60, w: 40, h: 12 }] }]
  render(<PageView doc={doc3} zoom={1} hits={hits} activeHit={0} onPageChange={() => {}} />)
  const hl = screen.getByTestId('hit-0-0')
  expect(hl).toHaveStyle({ left: `${72 * PT_TO_CSS}px`, width: `${40 * PT_TO_CSS}px` })
  expect(hl).toHaveClass('hit-active')
})

test('zoom-out keeps the same page and fraction under the viewport centre', () => {
  const { rerender } = render(<PageView doc={doc3} zoom={1} hits={[]} activeHit={0} onPageChange={() => {}} />)
  const el = screen.getByTestId('pageview')
  const before = layoutPages(doc3.pages, 1, 1200)
  const startTop = before[1].top + before[1].height * 0.25 - 400 // centre 25% into page 2
  el.scrollTop = startTop
  fireEvent.scroll(el)
  rerender(<PageView doc={doc3} zoom={0.5} hits={[]} activeHit={0} onPageChange={() => {}} />)
  const after = layoutPages(doc3.pages, 0.5, 1200)
  const centre = el.scrollTop + 400
  expect(pageAtOffset(after, centre)).toBe(1)
  expect((centre - after[1].top) / after[1].height).toBeCloseTo(0.25, 3)
})

test('selecting the same page twice scrolls twice', () => {
  const props = { doc: doc3, zoom: 1, hits: [], activeHit: 0, onPageChange: () => {} }
  const { rerender } = render(<PageView {...props} scrollToPage={1} scrollNonce={1} />)
  const el = screen.getByTestId('pageview')
  const expected = layoutPages(doc3.pages, 1, 1200)[1].top - PAGE_GAP_CSS
  expect(el.scrollTop).toBe(expected)
  el.scrollTop = 0
  scrollWrites.length = 0
  rerender(<PageView {...props} scrollToPage={1} scrollNonce={1} />)
  expect(scrollWrites).toEqual([]) // same request: no re-scroll
  rerender(<PageView {...props} scrollToPage={1} scrollNonce={2} />)
  expect(scrollWrites).toEqual([expected])
})

test('tile urls change with revision', () => {
  const props = { zoom: 1, hits: [], activeHit: 0, onPageChange: () => {} }
  const { rerender } = render(<PageView {...props} doc={{ ...doc3, revision: 4 }} />)
  const srcs = () => screen.getAllByRole('img').map((i) => i.getAttribute('src')!)
  expect(srcs().length).toBeGreaterThan(0)
  expect(srcs().every((s) => /\?r=4(&|$)/.test(s))).toBe(true)
  rerender(<PageView {...props} doc={{ ...doc3, revision: 5 }} />)
  expect(srcs().every((s) => /\?r=5(&|$)/.test(s))).toBe(true)
})

test('selective pageRevisions update preserves unaffected page DOM nodes and keeps gen unchanged', () => {
  const props = { zoom: 1, hits: [], activeHit: 0, onPageChange: () => {} }
  const docA: DocInfo = { ...doc3, revision: 1, pageRevisions: [1, 1, 1] }
  const { rerender } = render(<PageView {...props} doc={docA} />)
  const p0Before = screen.getAllByRole('img').filter((i) => i.getAttribute('src')!.includes('/tile/1/0/'))
  const p1Before = screen.getAllByRole('img').filter((i) => i.getAttribute('src')!.includes('/tile/1/1/'))
  expect(p0Before.length).toBeGreaterThan(0)
  expect(p1Before.length).toBeGreaterThan(0)

  const genBefore = Number(p0Before[0].getAttribute('src')!.match(/&gen=(\d+)/)?.[1])
  expect(genBefore).toBeGreaterThan(0)

  rerender(<PageView {...props} doc={{ ...docA, revision: 2, pageRevisions: [1, 2, 1] }} />)
  const p0After = screen.getAllByRole('img').filter((i) => i.getAttribute('src')!.includes('/tile/1/0/'))
  const p1After = screen.getAllByRole('img').filter((i) => i.getAttribute('src')!.includes('/tile/1/1/'))
  expect(p0After).toHaveLength(p0Before.length)
  p0Before.forEach((node, idx) => expect(p0After[idx]).toBe(node))
  expect(p0After.every((i) => /\?r=1(&|$)/.test(i.getAttribute('src')!))).toBe(true)
  expect(p1After.every((i) => /\?r=2(&|$)/.test(i.getAttribute('src')!))).toBe(true)
  expect(Number(p1After[0].getAttribute('src')!.match(/&gen=(\d+)/)?.[1])).toBe(genBefore)
})

test('viewport tiles get high fetchpriority and prio=visible while prefetch tiles get low fetchpriority and prio=prefetch', () => {
  render(<PageView doc={doc3} zoom={1} hits={[]} activeHit={0} onPageChange={() => {}} />)
  const imgs = screen.getAllByRole('img')
  const p0 = imgs.filter((i) => i.getAttribute('src')!.includes('/tile/1/0/'))
  const p1 = imgs.filter((i) => i.getAttribute('src')!.includes('/tile/1/1/'))
  // At scrollTop=0, viewHeight=800: page 0 is in viewport [0, 800], page 1 starts at 1088 (prefetch only)
  expect(p0.length).toBeGreaterThan(0)
  expect(p1.length).toBeGreaterThan(0)
  expect(p0.every((i) => i.getAttribute('fetchpriority') === 'high')).toBe(true)
  expect(p0.every((i) => i.getAttribute('src')!.includes('&prio=visible'))).toBe(true)
  expect(p1.every((i) => i.getAttribute('fetchpriority') === 'low')).toBe(true)
  expect(p1.every((i) => i.getAttribute('src')!.includes('&prio=prefetch'))).toBe(true)
  expect(imgs.every((i) => i.getAttribute('decoding') === 'async')).toBe(true)
})

test('gen advances monotonically on zoom and across unmount/remount', () => {
  const props = { doc: doc3, hits: [], activeHit: 0, onPageChange: () => {} }
  const first = render(<PageView {...props} zoom={1} />)
  const gen1 = Number(screen.getAllByRole('img')[0].getAttribute('src')!.match(/&gen=(\d+)/)?.[1])
  first.rerender(<PageView {...props} zoom={1.5} />)
  const gen2 = Number(screen.getAllByRole('img')[0].getAttribute('src')!.match(/&gen=(\d+)/)?.[1])
  expect(gen2).toBeGreaterThan(gen1)
  first.unmount()

  render(<PageView {...props} zoom={1} />)
  const gen3 = Number(screen.getAllByRole('img')[0].getAttribute('src')!.match(/&gen=(\d+)/)?.[1])
  expect(gen3).toBeGreaterThan(gen2)
})

test('a tile that has loaded keeps its address when the viewport generation moves on', () => {
  const props = { doc: doc3, zoom: 1, hits: [], activeHit: 0, onPageChange: () => {} }
  const view = render(<PageView {...props} />)
  const tile = (page: number) =>
    screen.getAllByRole('img').find((img) => img.getAttribute('src')!.includes(`/tile/1/${page}/`))!
  const loaded = tile(0).getAttribute('src')
  const pending = tile(1).getAttribute('src')
  fireEvent.load(tile(0))
  view.rerender(<PageView {...props} scrollToPage={0} />)
  expect(tile(1).getAttribute('src')).not.toBe(pending)
  expect(tile(0).getAttribute('src')).toBe(loaded)
})
