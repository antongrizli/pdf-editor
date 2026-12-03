import { cleanup, fireEvent, render } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import type { DocInfo } from '../api/types'
import PrintSheet, { printScale } from './PrintSheet'

afterEach(cleanup)

const doc = (pages: [number, number][]): DocInfo => ({
  id: 7, path: '/d/a.pdf', title: 'a.pdf', encrypted: false, revision: 3, dirty: false, canUndo: false, canRedo: false,
  pages: pages.map(([widthPt, heightPt], index) => ({ index, widthPt, heightPt, rotationDeg: 0 })),
})

test('renders every page as one whole-page image at about 144 dpi, hidden from the screen reader', () => {
  const { container } = render(<PrintSheet doc={doc([[612, 792], [595.28, 841.89]])} onReady={vi.fn()} onPageError={vi.fn()} />)
  expect(container.querySelector('.print-sheet')).toHaveAttribute('aria-hidden', 'true')
  const images = [...container.querySelectorAll('img')]
  expect(images).toHaveLength(2)
  expect(images[0].getAttribute('src')).toContain('/tile/7/0/2000/0/0/1224/1584.png?r=3')
  expect(images[1].getAttribute('src')).toContain('/tile/7/1/2000/0/0/1191/1684.png?r=3')
})

test('a very large page is scaled down so it fits one tile', () => {
  expect(printScale(612, 792)).toBe(2)
  const scale = printScale(2000, 3000)
  expect(scale).toBeLessThan(0.69)
  expect(Math.ceil(3000 * scale)).toBeLessThanOrEqual(2048)
  expect(Math.ceil(2000 * scale)).toBeLessThanOrEqual(2048)
})

test('reports ready once, after every distinct image has loaded', () => {
  const onReady = vi.fn()
  const { container } = render(<PrintSheet doc={doc([[612, 792], [612, 792], [612, 792]])} onReady={onReady} onPageError={vi.fn()} />)
  const [a, b, c] = [...container.querySelectorAll('img')]
  fireEvent.load(a)
  fireEvent.load(b)
  fireEvent.load(a)
  expect(onReady).not.toHaveBeenCalled()
  fireEvent.load(c)
  expect(onReady).toHaveBeenCalledOnce()
  fireEvent.load(a) // a repeated event changes nothing
  expect(onReady).toHaveBeenCalledOnce()
})

test('uses per-page pageRevisions when present and preserves png format without gen', () => {
  const pagedDoc: DocInfo = {
    ...doc([[612, 792], [595.28, 841.89]]),
    revision: 9,
    pageRevisions: [2, 7],
  }
  const { container } = render(<PrintSheet doc={pagedDoc} onReady={vi.fn()} onPageError={vi.fn()} />)
  const images = [...container.querySelectorAll('img')]
  expect(images[0].getAttribute('src')).toContain('/tile/7/0/2000/0/0/1224/1584.png?r=2')
  expect(images[1].getAttribute('src')).toContain('/tile/7/1/2000/0/0/1191/1684.png?r=7')
})
