import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import AreaHandles from './AreaHandles'

const page = { widthPt: 600, heightPt: 800 }
const frame = { x: 100, y: 200, w: 200, h: 60 }

beforeEach(() => { vi.stubGlobal('PointerEvent', MouseEvent) })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

function setup(scale = 2) {
  const onChange = vi.fn()
  const onCancelDrag = vi.fn()
  render(<AreaHandles frame={frame} page={page} scale={scale} minLinePt={14} onChange={onChange} onCancelDrag={onCancelDrag} />)
  return { onChange, onCancelDrag }
}

function capture(handle: HTMLElement) {
  handle.setPointerCapture = vi.fn()
  handle.releasePointerCapture = vi.fn()
  return handle
}

test('dragging the right handle 40 CSS px at scale 2 widens by 20 pt', () => {
  const { onChange } = setup()
  const handle = capture(screen.getByRole('separator', { name: 'Resize width (right)' }))
  fireEvent.pointerDown(handle, { clientX: 600, clientY: 440, button: 0, pointerId: 1 })
  expect(handle.setPointerCapture).toHaveBeenCalled()
  fireEvent.pointerMove(handle, { clientX: 640, clientY: 440, pointerId: 1 })
  expect(onChange).toHaveBeenLastCalledWith({ x: 100, y: 200, w: 220, h: 60 })
})

test('the move grip, left handle and bottom handle each change their own dimension', () => {
  const { onChange } = setup(1)
  const grip = capture(screen.getByRole('separator', { name: 'Move text area' }))
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 170, clientY: 180, pointerId: 1 })
  expect(onChange).toHaveBeenLastCalledWith({ x: 120, y: 190, w: 200, h: 60 })
  fireEvent.pointerUp(grip, { clientX: 170, clientY: 180, pointerId: 1 })

  const left = capture(screen.getByRole('separator', { name: 'Resize width (left)' }))
  fireEvent.pointerDown(left, { clientX: 100, clientY: 230, button: 0, pointerId: 2 })
  fireEvent.pointerMove(left, { clientX: 80, clientY: 230, pointerId: 2 })
  expect(onChange).toHaveBeenLastCalledWith({ x: 80, y: 200, w: 220, h: 60 })
  fireEvent.pointerUp(left, { clientX: 80, clientY: 230, pointerId: 2 })

  const bottom = capture(screen.getByRole('separator', { name: 'Resize height' }))
  fireEvent.pointerDown(bottom, { clientX: 200, clientY: 260, button: 0, pointerId: 3 })
  fireEvent.pointerMove(bottom, { clientX: 200, clientY: 300, pointerId: 3 })
  expect(onChange).toHaveBeenLastCalledWith({ x: 100, y: 200, w: 200, h: 100 })
})

test('Escape during a drag restores the start frame and reports the cancel, once', () => {
  const { onChange, onCancelDrag } = setup(1)
  const handle = capture(screen.getByRole('separator', { name: 'Resize width (right)' }))
  fireEvent.pointerDown(handle, { clientX: 300, clientY: 230, button: 0, pointerId: 1 })
  fireEvent.pointerMove(handle, { clientX: 360, clientY: 230, pointerId: 1 })
  fireEvent.keyDown(window, { key: 'Escape' })
  expect(onChange).toHaveBeenLastCalledWith(frame)
  expect(onCancelDrag).toHaveBeenCalledTimes(1)
  fireEvent.pointerMove(handle, { clientX: 400, clientY: 230, pointerId: 1 })
  expect(onChange).toHaveBeenCalledTimes(2) // the move and the restore; the drag is over
})

test('Escape with no drag in progress is left alone', () => {
  const { onCancelDrag } = setup()
  const event = new KeyboardEvent('keydown', { key: 'Escape', cancelable: true })
  window.dispatchEvent(event)
  expect(onCancelDrag).not.toHaveBeenCalled()
  expect(event.defaultPrevented).toBe(false)
})

test('the handles are exempt from the editor’s click-away commit', () => {
  setup()
  expect(screen.getByRole('group', { name: 'Text area handles' })).toHaveAttribute('data-text-toolbar')
})

test('arrow keys on a focused handle nudge by 1 pt, Shift by 10 pt, and stay on the page', () => {
  const { onChange } = setup()
  const grip = screen.getByRole('separator', { name: 'Move text area' })
  expect(grip).toHaveAttribute('tabindex', '0')
  fireEvent.keyDown(grip, { key: 'ArrowRight' })
  expect(onChange).toHaveBeenLastCalledWith({ ...frame, x: 101 })
  fireEvent.keyDown(grip, { key: 'ArrowDown', shiftKey: true })
  expect(onChange).toHaveBeenLastCalledWith({ ...frame, y: 210 })
  fireEvent.keyDown(grip, { key: 'ArrowLeft', shiftKey: true })
  expect(onChange).toHaveBeenLastCalledWith({ ...frame, x: 90 })
})

test('arrow keys on an edge handle resize that edge, and other keys do nothing', () => {
  const { onChange } = setup()
  fireEvent.keyDown(screen.getByRole('separator', { name: 'Resize width (right)' }), { key: 'ArrowRight' })
  expect(onChange).toHaveBeenLastCalledWith({ ...frame, w: 201 })
  fireEvent.keyDown(screen.getByRole('separator', { name: 'Resize height' }), { key: 'ArrowUp', shiftKey: true })
  expect(onChange).toHaveBeenLastCalledWith({ ...frame, h: 50 })
  onChange.mockClear()
  fireEvent.keyDown(screen.getByRole('separator', { name: 'Move text area' }), { key: 'a' })
  expect(onChange).not.toHaveBeenCalled()
})

test('onCommit reports the final frame once on release, and not after Escape', () => {
  const onChange = vi.fn()
  const onCommit = vi.fn()
  render(<AreaHandles frame={frame} page={page} scale={1} minLinePt={14} onChange={onChange} onCancelDrag={vi.fn()} onCommit={onCommit} />)
  const grip = capture(screen.getByRole('separator', { name: 'Move text area' }))
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 170, clientY: 180, pointerId: 1 })
  fireEvent.pointerUp(grip, { clientX: 170, clientY: 180, pointerId: 1 })
  expect(onCommit).toHaveBeenCalledTimes(1)
  expect(onCommit).toHaveBeenCalledWith({ x: 120, y: 190, w: 200, h: 60 })
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 2 })
  fireEvent.pointerMove(grip, { clientX: 190, clientY: 190, pointerId: 2 })
  fireEvent.keyDown(window, { key: 'Escape' })
  expect(onCommit).toHaveBeenCalledTimes(1)
})

test('a release without movement commits nothing, and a keyboard nudge commits at once', () => {
  const onCommit = vi.fn()
  render(<AreaHandles frame={frame} page={page} scale={1} minLinePt={14} onChange={vi.fn()} onCancelDrag={vi.fn()} onCommit={onCommit} />)
  const grip = capture(screen.getByRole('separator', { name: 'Move text area' }))
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerUp(grip, { clientX: 150, clientY: 190, pointerId: 1 })
  expect(onCommit).not.toHaveBeenCalled()
  fireEvent.keyDown(grip, { key: 'ArrowRight' })
  expect(onCommit).toHaveBeenCalledWith({ x: 101, y: 200, w: 200, h: 60 })
})

test('moveOnly leaves just the move grip', () => {
  render(<AreaHandles frame={frame} page={page} scale={1} minLinePt={14} moveOnly onChange={vi.fn()} onCancelDrag={vi.fn()} />)
  expect(screen.getAllByRole('separator')).toHaveLength(1)
  expect(screen.getByRole('separator', { name: 'Move text area' })).toBeInTheDocument()
})
