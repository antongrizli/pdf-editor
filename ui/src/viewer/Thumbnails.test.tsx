import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import type { ComponentProps } from 'react'
import type { DocInfo } from '../api/types'
import Thumbnails from './Thumbnails'

const page = (index: number) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })

const doc: DocInfo = {
  id: 1,
  path: '/tmp/x.pdf', title: 'x.pdf',
  encrypted: false,
  revision: 0,
  dirty: false,
  canUndo: false,
  canRedo: false,
  pages: [
    { index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 },
    { index: 1, widthPt: 842, heightPt: 595, rotationDeg: 0 },
  ],
}

const doc3: DocInfo = { ...doc, pages: [page(0), page(1), page(2)] }

const noop = () => {}
const handlers: Pick<ComponentProps<typeof Thumbnails>,
  'canEditPages' | 'onSelect' | 'onSelectionChange' | 'onMove' | 'onRotate' | 'onAdd' | 'onContextMenu' | 'onDelete'> = {
  canEditPages: true,
  onSelect: noop,
  onSelectionChange: noop,
  onMove: noop,
  onRotate: noop,
  onAdd: noop,
  onContextMenu: noop,
  onDelete: noop,
}

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

// jsdom lacks pointer capture and layout-based hit testing.
if (!('PointerEvent' in window)) {
  Object.defineProperty(window, 'PointerEvent', {
    value: class PointerEvent extends MouseEvent { pointerId = 1 },
    configurable: true,
  })
}
Object.assign(Element.prototype, {
  setPointerCapture: noop,
  releasePointerCapture: noop,
  hasPointerCapture: () => false,
})

/** Renders a 3-page doc whose thumbs are stacked 200px tall each. */
function renderStacked(props: Partial<typeof handlers> & { selected?: number[] } = {}) {
  render(<Thumbnails doc={doc3} currentPage={0} selected={[]} {...handlers} {...props} />)
  return stackThumbs()
}

function stackThumbs() {
  const thumbs = screen.getAllByRole('option')
  thumbs.forEach((thumb, i) => {
    thumb.getBoundingClientRect = () => new DOMRect(0, i * 200, 160, 200)
  })
  const nav = screen.getByRole('listbox')
  nav.getBoundingClientRect = () => new DOMRect(0, 0, 180, 600)
  document.elementFromPoint = (_x, y) => thumbs[Math.min(2, Math.floor(y / 200))]
  return thumbs
}

function drag(from: HTMLElement, toY: number) {
  const nav = screen.getByRole('listbox')
  fireEvent.pointerDown(from, { button: 0, clientY: from.getBoundingClientRect().top + 50 })
  fireEvent.pointerMove(nav, { clientY: toY })
  fireEvent.pointerUp(nav, { clientY: toY })
}

test('thumbnails reserve an aspect-ratio box and request dpr-scaled pixels', () => {
  vi.stubGlobal('devicePixelRatio', 2)
  render(<Thumbnails doc={doc} currentPage={0} selected={[]} {...handlers} />)
  const [a, b] = screen.getAllByRole('img')
  expect(a.getAttribute('src')).toMatch(/\/thumb\/1\/0\/320\.png\?r=0$/)
  expect(a).toHaveAttribute('width', '124') // 612/792 * 160
  expect(a).toHaveAttribute('height', '160')
  expect(b.getAttribute('src')).toMatch(/\/thumb\/1\/1\/320\.png\?r=0$/)
  expect(b).toHaveAttribute('width', '160')
  expect(b).toHaveAttribute('height', '113') // 595/842 * 160
})

test('thumb urls change with revision', () => {
  const { rerender } = render(<Thumbnails doc={{ ...doc, revision: 4 }} currentPage={0} selected={[]} {...handlers} />)
  const srcs = () => screen.getAllByRole('img').map((i) => i.getAttribute('src')!)
  expect(srcs().every((s) => s.endsWith('?r=4'))).toBe(true)
  rerender(<Thumbnails doc={{ ...doc, revision: 5 }} currentPage={0} selected={[]} {...handlers} />)
  expect(srcs().every((s) => s.endsWith('?r=5'))).toBe(true)
})

test('the nav is a multi-select listbox and selected thumbs are marked', () => {
  renderStacked({ selected: [0, 2] })
  const list = screen.getByRole('listbox')
  expect(list).toHaveAttribute('aria-multiselectable', 'true')
  const thumbs = screen.getAllByRole('option')
  expect(thumbs.map((t) => t.getAttribute('aria-selected'))).toEqual(['true', 'false', 'true'])
})

test('drop page 0 on the lower half of page 2 moves it to index 2', () => {
  const onMove = vi.fn()
  const [t0, , t2] = renderStacked({ onMove })
  drag(t0, 550)
  expect(onMove).toHaveBeenCalledWith([0], 2)
  expect(t2).not.toHaveClass('thumb-drop-after')
})

test('releasing immediately after a move uses the latest insertion point', () => {
  const onMove = vi.fn()
  const [t0] = renderStacked({ onMove })
  const nav = screen.getByRole('listbox')
  fireEvent.pointerDown(t0, { button: 0, clientY: 50 })
  fireEvent.pointerMove(nav, { clientY: 250 })
  act(() => {
    fireEvent.pointerMove(nav, { clientY: 550 })
    fireEvent.pointerUp(nav, { clientY: 550 })
  })
  expect(onMove).toHaveBeenCalledWith([0], 2)
})

test.each([
  ['revision', { ...doc3, revision: 1 }],
  ['document ID', { ...doc3, id: 2 }],
])('a changed %s cancels the drag', (_change, updatedDoc) => {
  const onMove = vi.fn()
  const props = { ...handlers, currentPage: 0, selected: [1], onMove }
  const { rerender } = render(<Thumbnails {...props} doc={doc3} />)
  const [t0, t1] = stackThumbs()
  const nav = screen.getByRole('listbox')
  fireEvent.pointerDown(t1, { button: 0, clientY: 250 })
  fireEvent.pointerMove(nav, { clientY: 50 })
  expect(t0).toHaveClass('thumb-drop-before')
  rerender(<Thumbnails {...props} doc={updatedDoc} />)
  const dragEndedBeforeRelease = !nav.classList.contains('thumb-dragging')
  fireEvent.pointerUp(nav, { clientY: 50 })
  expect(onMove).not.toHaveBeenCalled()
  expect(dragEndedBeforeRelease).toBe(true)
})

test('dragging a selected thumb drags the whole selection', () => {
  const onMove = vi.fn()
  const [, t1] = renderStacked({ onMove, selected: [0, 1] })
  drag(t1, 550)
  expect(onMove).toHaveBeenCalledWith([0, 1], 1)
})

test('dragging an unselected thumb drags just that page', () => {
  const onMove = vi.fn()
  const [, , t2] = renderStacked({ onMove, selected: [1] })
  drag(t2, 50)
  expect(onMove).toHaveBeenCalledWith([2], 0)
})

test('dropping a page back where it was does nothing', () => {
  const onMove = vi.fn()
  const [, t1] = renderStacked({ onMove })
  const nav = screen.getByRole('listbox')
  fireEvent.pointerDown(t1, { button: 0, clientY: 250 })
  fireEvent.pointerMove(nav, { clientY: 254 })
  expect(t1).toHaveClass('thumb-drop-before')
  fireEvent.pointerUp(nav, { clientY: 254 })
  expect(onMove).not.toHaveBeenCalled()
})

test('the drop line follows the insertion point during the move', () => {
  const [t0, , t2] = renderStacked()
  const nav = screen.getByRole('listbox')
  fireEvent.pointerDown(t0, { button: 0, clientY: 50 })
  fireEvent.pointerMove(nav, { clientY: 550 })
  expect(nav).toHaveClass('thumb-dragging')
  expect(t2).toHaveClass('thumb-drop-after')
  fireEvent.pointerMove(nav, { clientY: 40 })
  expect(t2).not.toHaveClass('thumb-drop-after')
  expect(t0).toHaveClass('thumb-drop-before')
  fireEvent.pointerUp(nav, { clientY: 40 })
  expect(nav).not.toHaveClass('thumb-dragging')
  expect(t0).not.toHaveClass('thumb-drop-before')
})

test('movement under 4px is a click, not a drag', () => {
  const onMove = vi.fn()
  const onSelectionChange = vi.fn()
  const onSelect = vi.fn()
  const [t0] = renderStacked({ onMove, onSelectionChange, onSelect })
  const nav = screen.getByRole('listbox')
  fireEvent.pointerDown(t0, { button: 0, clientY: 50 })
  fireEvent.pointerMove(nav, { clientY: 53 })
  expect(nav.querySelector('.thumb-drop-before, .thumb-drop-after')).toBeNull()
  fireEvent.pointerUp(nav, { clientY: 53 })
  fireEvent.click(t0)
  expect(onMove).not.toHaveBeenCalled()
  expect(onSelectionChange).toHaveBeenCalledWith([0])
  expect(onSelect).toHaveBeenCalledWith(0)
})

test('the click that ends a drag does not change the selection', () => {
  const onSelectionChange = vi.fn()
  const onSelect = vi.fn()
  const [t0] = renderStacked({ onSelectionChange, onSelect })
  drag(t0, 550)
  fireEvent.click(t0, { detail: 1 })
  expect(onSelectionChange).not.toHaveBeenCalled()
  expect(onSelect).not.toHaveBeenCalled()
  fireEvent.click(t0, { detail: 1 })
  expect(onSelectionChange).toHaveBeenCalledWith([0])
})

test('keyboard activation does not consume the pending pointer click', async () => {
  const onSelectionChange = vi.fn()
  const [t0] = renderStacked({ onSelectionChange })
  t0.focus()
  drag(t0, 550)
  await userEvent.keyboard('{Enter}')
  expect(onSelectionChange).toHaveBeenCalledWith([0])
  fireEvent.click(t0, { detail: 1 })
  expect(onSelectionChange).toHaveBeenCalledTimes(1)
})

test('Escape cancels a drag', () => {
  const onMove = vi.fn()
  const [t0, , t2] = renderStacked({ onMove })
  const nav = screen.getByRole('listbox')
  fireEvent.pointerDown(t0, { button: 0, clientY: 50 })
  fireEvent.pointerMove(nav, { clientY: 550 })
  expect(t2).toHaveClass('thumb-drop-after')
  fireEvent.keyDown(nav, { key: 'Escape' })
  expect(t2).not.toHaveClass('thumb-drop-after')
  fireEvent.pointerUp(nav, { clientY: 550 })
  expect(onMove).not.toHaveBeenCalled()
})

test.each([fireEvent.pointerCancel, fireEvent.lostPointerCapture])(
  'pointer cancellation clears the drag before release (%#)',
  (cancel) => {
    const onMove = vi.fn()
    const [t0, , t2] = renderStacked({ onMove })
    const nav = screen.getByRole('listbox')
    fireEvent.pointerDown(t0, { button: 0, clientY: 50 })
    fireEvent.pointerMove(nav, { clientY: 550 })
    expect(t2).toHaveClass('thumb-drop-after')
    cancel(nav)
    expect(t2).not.toHaveClass('thumb-drop-after')
    fireEvent.pointerUp(nav, { clientY: 550 })
    expect(onMove).not.toHaveBeenCalled()
  },
)

test('a canceled pointer gesture leaves keyboard activation intact', async () => {
  const onSelectionChange = vi.fn()
  const onSelect = vi.fn()
  const [t0] = renderStacked({ onSelectionChange, onSelect })
  const nav = screen.getByRole('listbox')
  t0.focus()
  fireEvent.pointerDown(t0, { button: 0, clientY: 50 })
  fireEvent.pointerMove(nav, { clientY: 550 })
  fireEvent.pointerCancel(nav)
  await userEvent.keyboard('{Enter}')
  expect(onSelectionChange).toHaveBeenCalledWith([0])
  expect(onSelect).toHaveBeenCalledWith(0)
})

test('right button does not start a drag', () => {
  const onMove = vi.fn()
  const [t0, , t2] = renderStacked({ onMove })
  const nav = screen.getByRole('listbox')
  fireEvent.pointerDown(t0, { button: 2, clientY: 50 })
  fireEvent.pointerMove(nav, { clientY: 550 })
  expect(t2).not.toHaveClass('thumb-drop-after')
  fireEvent.pointerUp(nav, { button: 2, clientY: 550 })
  expect(onMove).not.toHaveBeenCalled()
})

test('dragging near the bottom edge scrolls the strip', () => {
  const [t0] = renderStacked()
  const nav = screen.getByRole('listbox')
  fireEvent.pointerDown(t0, { button: 0, clientY: 50 })
  fireEvent.pointerMove(nav, { clientY: 590 })
  expect(nav.scrollTop).toBe(16)
})

test('externalDropBefore draws the line', () => {
  const props = { doc: doc3, currentPage: 0, selected: [], ...handlers }
  const { rerender } = render(<Thumbnails {...props} externalDropBefore={3} />)
  const [t0, , t2] = screen.getAllByRole('option')
  expect(t2).toHaveClass('thumb-drop-after')
  rerender(<Thumbnails {...props} externalDropBefore={0} />)
  expect(t2).not.toHaveClass('thumb-drop-after')
  expect(t0).toHaveClass('thumb-drop-before')
})

test('plain click selects and jumps; modifier clicks do not jump', () => {
  const onSelect = vi.fn()
  const onSelectionChange = vi.fn()
  const [t0, , t2] = renderStacked({ onSelect, onSelectionChange })
  fireEvent.click(t0)
  expect(onSelectionChange).toHaveBeenLastCalledWith([0])
  expect(onSelect).toHaveBeenCalledWith(0)
  fireEvent.click(t2, { metaKey: true })
  expect(onSelectionChange).toHaveBeenCalledTimes(2)
  expect(onSelect).toHaveBeenCalledTimes(1) // modifier clicks do not jump
})

test('cmd-click builds a multi-selection', () => {
  const onSelectionChange = vi.fn()
  const { rerender } = render(<Thumbnails doc={doc3} currentPage={0} selected={[]} {...handlers} onSelectionChange={onSelectionChange} />)
  fireEvent.click(screen.getAllByRole('option')[0])
  expect(onSelectionChange).toHaveBeenLastCalledWith([0])
  rerender(<Thumbnails doc={doc3} currentPage={0} selected={[0]} {...handlers} onSelectionChange={onSelectionChange} />)
  fireEvent.click(screen.getAllByRole('option')[2], { metaKey: true })
  expect(onSelectionChange).toHaveBeenLastCalledWith([0, 2])
})

test('shift-click selects a range from the last clicked page', () => {
  const onSelectionChange = vi.fn()
  const props = { doc: doc3, currentPage: 0, ...handlers, onSelectionChange }
  const { rerender } = render(<Thumbnails {...props} selected={[]} />)
  fireEvent.click(screen.getAllByRole('option')[2])
  rerender(<Thumbnails {...props} selected={[2]} />)
  fireEvent.click(screen.getAllByRole('option')[0], { shiftKey: true })
  expect(onSelectionChange).toHaveBeenLastCalledWith([0, 1, 2])
})

test('Delete key asks to delete the selection', () => {
  const onDelete = vi.fn()
  renderStacked({ onDelete, selected: [1] })
  const nav = screen.getByRole('listbox')
  nav.focus()
  fireEvent.keyDown(nav, { key: 'Delete' })
  expect(onDelete).toHaveBeenCalledTimes(1)
  fireEvent.keyDown(nav, { key: 'Backspace' })
  expect(onDelete).toHaveBeenCalledTimes(2)
})

test('Delete key with nothing selected does nothing', () => {
  const onDelete = vi.fn()
  renderStacked({ onDelete })
  fireEvent.keyDown(screen.getByRole('listbox'), { key: 'Delete' })
  expect(onDelete).not.toHaveBeenCalled()
})

test('right-click opens the context menu for that page', () => {
  const onContextMenu = vi.fn()
  const [, t1] = renderStacked({ onContextMenu })
  fireEvent.contextMenu(t1, { clientX: 10, clientY: 20 })
  expect(onContextMenu).toHaveBeenCalledWith(1, 10, 20)
})

test('rotation buttons act on their own page and the last button offers both ways to add pages', async () => {
  const onRotate = vi.fn()
  const onAdd = vi.fn()
  const onSelectionChange = vi.fn()
  renderStacked({ onRotate, onAdd, onSelectionChange, selected: [0] })
  const user = userEvent.setup()
  await user.click(screen.getByRole('button', { name: 'Rotate page 2 left' }))
  expect(onRotate).toHaveBeenCalledWith(1, 'rotateLeft')
  expect(onSelectionChange).not.toHaveBeenCalled()
  const add = screen.getByRole('button', { name: 'Add Pages' })
  expect(screen.getByRole('listbox').lastElementChild).toBe(add)
  await user.click(add)
  await user.click(screen.getByRole('menuitem', { name: 'Add Blank Page' }))
  expect(onAdd).toHaveBeenCalledWith('insertBlankAfter')
  await user.click(add)
  await user.click(screen.getByRole('menuitem', { name: 'Add Pages from PDF…' }))
  expect(onAdd).toHaveBeenCalledWith('insertFromFile')
})

test('Viewing mode prevents drag and disables adding pages', () => {
  const onMove = vi.fn()
  const [first] = renderStacked({ canEditPages: false, onMove })
  drag(first, 550)
  expect(onMove).not.toHaveBeenCalled()
  expect(screen.queryByRole('button', { name: 'Rotate page 1 left' })).not.toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Add Pages' })).toBeDisabled()
})

test('selective pageRevisions update preserves unaffected thumbnail DOM nodes', () => {
  const docA: DocInfo = { ...doc3, revision: 1, pageRevisions: [1, 1, 1] }
  const { rerender } = render(<Thumbnails doc={docA} currentPage={0} selected={[]} {...handlers} />)
  const imgsBefore = screen.getAllByRole('img')
  const p0Before = imgsBefore[0]
  const p2Before = imgsBefore[2]

  rerender(<Thumbnails doc={{ ...docA, revision: 2, pageRevisions: [1, 2, 1] }} currentPage={0} selected={[]} {...handlers} />)
  const imgsAfter = screen.getAllByRole('img')
  expect(imgsAfter[0]).toBe(p0Before)
  expect(imgsAfter[2]).toBe(p2Before)
  expect(imgsAfter[0].getAttribute('src')).toMatch(/\?r=1$/)
  expect(imgsAfter[1].getAttribute('src')).toMatch(/\?r=2$/)
  expect(imgsAfter[2].getAttribute('src')).toMatch(/\?r=1$/)
})

test('virtualizes 200-page document, handles offscreen currentPage jump and keyboard navigation', () => {
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(600)
  const doc200: DocInfo = {
    ...doc,
    id: 20,
    pages: Array.from({ length: 200 }, (_, i) => page(i)),
  }
  const { rerender } = render(<Thumbnails doc={doc200} currentPage={0} selected={[]} {...handlers} />)
  const nav = screen.getByRole('listbox')
  const initialOptions = screen.getAllByRole('option')
  expect(initialOptions.length).toBeGreaterThan(0)
  expect(initialOptions.length).toBeLessThan(30)
  expect(initialOptions[0]).toHaveAttribute('aria-setsize', '200')
  expect(initialOptions[0]).toHaveAttribute('aria-posinset', '1')

  // Jump to offscreen page 150
  rerender(<Thumbnails doc={doc200} currentPage={150} selected={[]} {...handlers} />)
  expect(nav.scrollTop).toBeGreaterThan(0)
  const p150 = screen.getByRole('option', { name: 'Go to page 151' })
  expect(p150).toBeInTheDocument()

  // Keyboard navigation across virtualized boundaries
  p150.focus()
  fireEvent.keyDown(nav, { key: 'ArrowDown' })
  expect(document.activeElement).toBe(screen.getByRole('option', { name: 'Go to page 152' }))
  fireEvent.keyDown(nav, { key: 'ArrowUp' })
  expect(document.activeElement).toBe(screen.getByRole('option', { name: 'Go to page 151' }))
  fireEvent.keyDown(nav, { key: 'End' })
  expect(document.activeElement).toBe(screen.getByRole('option', { name: 'Go to page 200' }))
  fireEvent.keyDown(nav, { key: 'Home' })
  expect(document.activeElement).toBe(screen.getByRole('option', { name: 'Go to page 1' }))
})

test('mid-drag auto-scroll past source page still completes onMove on drop', () => {
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(400)
  const onMove = vi.fn()
  const doc50: DocInfo = {
    ...doc,
    id: 30,
    pages: Array.from({ length: 50 }, (_, i) => page(i)),
  }
  render(<Thumbnails doc={doc50} currentPage={0} selected={[]} {...handlers} onMove={onMove} />)
  const nav = screen.getByRole('listbox')
  nav.getBoundingClientRect = () => new DOMRect(0, 0, 180, 400)
  const t0 = screen.getByRole('option', { name: 'Go to page 1' })
  fireEvent.pointerDown(t0, { button: 0, pointerId: 1, clientX: 50, clientY: 50 })

  // Simulate scrolling down far enough that page 0 unmounts
  nav.scrollTop = 5000
  fireEvent.scroll(nav)
  expect(screen.queryByRole('option', { name: 'Go to page 1' })).not.toBeInTheDocument()

  const visibleOpts = screen.getAllByRole('option')
  const target = visibleOpts[visibleOpts.length - 1]
  const targetPage = Number(target.getAttribute('data-page'))
  target.getBoundingClientRect = () => new DOMRect(0, 200, 160, 180)
  document.elementFromPoint = () => target

  fireEvent.pointerMove(nav, { pointerId: 1, clientX: 50, clientY: 350 })
  fireEvent.pointerUp(nav, { pointerId: 1, clientX: 50, clientY: 350 })
  expect(onMove).toHaveBeenCalledWith([0], targetPage)
})

test('initial mount at offscreen currentPage=150 scrolls it into view and mounts it', () => {
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(600)
  const doc200: DocInfo = {
    ...doc,
    id: 21,
    pages: Array.from({ length: 200 }, (_, i) => page(i)),
  }
  render(<Thumbnails doc={doc200} currentPage={150} selected={[]} {...handlers} />)
  const nav = screen.getByRole('listbox')
  const p150 = screen.getByRole('option', { name: 'Go to page 151' })
  expect(p150).toBeInTheDocument()
  // For 612x792 pages: top=8+150*(186+8)=29108, bottom=29108+186=29294
  expect(nav.scrollTop).toBeLessThanOrEqual(29108)
  expect(nav.scrollTop + 600).toBeGreaterThanOrEqual(29294)
})

test('collapsed sidebar jump to currentPage=150 scrolls into view once expanded without fighting later manual scroll', () => {
  let height = 0
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockImplementation(() => height)
  let roCb: ResizeObserverCallback | null = null
  vi.stubGlobal(
    'ResizeObserver',
    class {
      constructor(cb: ResizeObserverCallback) {
        roCb = cb
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  )
  const doc200: DocInfo = {
    ...doc,
    id: 22,
    pages: Array.from({ length: 200 }, (_, i) => page(i)),
  }
  const { rerender } = render(<Thumbnails doc={doc200} currentPage={0} selected={[]} {...handlers} />)
  const nav = screen.getByRole('listbox')

  // Jump while collapsed (clientHeight === 0)
  rerender(<Thumbnails doc={doc200} currentPage={150} selected={[]} {...handlers} />)

  // Expand sidebar to 600px and trigger ResizeObserver
  height = 600
  act(() => {
    roCb?.([], {} as ResizeObserver)
  })

  const p150 = screen.getByRole('option', { name: 'Go to page 151' })
  expect(p150).toBeInTheDocument()
  expect(nav.scrollTop).toBeLessThanOrEqual(29108)
  expect(nav.scrollTop + 600).toBeGreaterThanOrEqual(29294)

  // User manually scrolls away; subsequent unrelated resize must not jump back to page 150
  nav.scrollTop = 1000
  fireEvent.scroll(nav)
  height = 700
  act(() => {
    roCb?.([], {} as ResizeObserver)
  })
  expect(nav.scrollTop).toBe(1000)
})

test('virtualization spacers set pointerEvents: none so drops over topSpacer cannot hit spacer', () => {
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(600)
  const doc200: DocInfo = {
    ...doc,
    id: 23,
    pages: Array.from({ length: 200 }, (_, i) => page(i)),
  }
  render(<Thumbnails doc={doc200} currentPage={100} selected={[]} {...handlers} />)
  const nav = screen.getByRole('listbox')
  const spacers = nav.querySelectorAll<HTMLElement>('.thumbnail-spacer')
  expect(spacers).toHaveLength(2)
  spacers.forEach((spacer) => {
    expect(spacer.style.pointerEvents).toBe('none')
  })
})
