import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { DocInfo } from '../api/types'
import { CompareView } from './CompareView'

const original: DocInfo = {
  id: 7, path: '/x/Form.pdf', title: 'Form.pdf', encrypted: false, revision: 4,
  dirty: true, canUndo: true, canRedo: false,
  pages: [0, 1, 2].map((index) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })),
}
const compressed = { ...original, id: 19, path: null, revision: 6 }

beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(800)
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(600)
  vi.stubGlobal('ResizeObserver', class {
    observe() {}
    disconnect() {}
  })
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

test('renders both columns for the chosen page with each doc id', () => {
  render(<CompareView original={original} compressed={compressed} zoom={1} page={2} onPage={vi.fn()} />)
  const left = within(screen.getByRole('region', { name: 'Original' })).getAllByRole('img')
  const right = within(screen.getByRole('region', { name: 'Compressed' })).getAllByRole('img')
  left.forEach((img) => expect(img.getAttribute('src')).toMatch(/\/tile\/7\/2\/.*\?r=4$/))
  right.forEach((img) => expect(img.getAttribute('src')).toMatch(/\/tile\/19\/2\/.*\?r=0$/))
})

test('page picker clamps and reports', () => {
  const onPage = vi.fn()
  render(<CompareView original={original} compressed={compressed} zoom={1} page={2} onPage={onPage} />)
  expect(screen.getByText('3 / 3')).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Next page' }))
  expect(onPage).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: 'Previous page' }))
  expect(onPage).toHaveBeenCalledExactlyOnceWith(1)
})

test('compressed column waits for the result', () => {
  render(
    <CompareView original={original} compressed={null} zoom={1} page={0} onPage={vi.fn()}
      progressText="Compressing — removing unused data…" />,
  )
  const right = within(screen.getByRole('region', { name: 'Compressed' }))
  expect(right.queryByRole('img')).not.toBeInTheDocument()
  expect(right.getByText('Compressing — removing unused data…')).toBeInTheDocument()
})

test('the active search match is visible in the original column', () => {
  render(
    <CompareView original={original} compressed={compressed} zoom={1} page={0} onPage={vi.fn()}
      activeHit={{ page: 0, rects: [{ x: 30, y: 660, w: 60, h: 15 }] }} />,
  )
  const compare = screen.getByRole('region', { name: 'Page comparison' })
  const left = screen.getByRole('region', { name: 'Original' })
  const right = screen.getByRole('region', { name: 'Compressed' })
  expect(left.querySelector('.hit-active')).toHaveStyle({ left: '40px', top: '880px', width: '80px', height: '20px' })
  expect(right.querySelector('.hit-active')).not.toBeInTheDocument()
  const visibleTop = 896 - compare.scrollTop
  expect(visibleTop).toBeGreaterThanOrEqual(0)
  expect(visibleTop).toBeLessThan(compare.clientHeight)
})

test('uses per-page pageRevisions when present without emitting gen', () => {
  const origWithPages: DocInfo = { ...original, revision: 10, pageRevisions: [1, 2, 9] }
  const compWithPages: DocInfo = { ...compressed, revision: 12, pageRevisions: [3, 4, 5] }
  render(<CompareView original={origWithPages} compressed={compWithPages} zoom={1} page={2} onPage={vi.fn()} />)
  const left = within(screen.getByRole('region', { name: 'Original' })).getAllByRole('img')
  const right = within(screen.getByRole('region', { name: 'Compressed' })).getAllByRole('img')
  left.forEach((img) => expect(img.getAttribute('src')).toMatch(/\/tile\/7\/2\/.*\.bmp\?r=9$/))
  right.forEach((img) => expect(img.getAttribute('src')).toMatch(/\/tile\/19\/2\/.*\.bmp\?r=5$/))
})
