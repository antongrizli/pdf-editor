import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { AnnotationInfo } from '../api/types'
import AnnotationAdjust from './AnnotationAdjust'

beforeEach(() => vi.stubGlobal('PointerEvent', MouseEvent))
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const page = { widthPt: 600, heightPt: 800 }
const base: AnnotationInfo = {
  id: 41, subtype: 'Highlight', rect: { x: 100, y: 200, w: 200, h: 60 }, color: [255, 235, 0],
  contents: '', editable: true, fontSize: null, lineWidth: null, fill: null,
}

function setup(annotation: Partial<AnnotationInfo> = {}, busy = false, scale = 1) {
  const onApply = vi.fn()
  const onDelete = vi.fn()
  render(<AnnotationAdjust annotation={{ ...base, ...annotation }} page={page} scale={scale} busy={busy} onApply={onApply} onDelete={onDelete} />)
  return { onApply, onDelete }
}

function grab(name: string) {
  const handle = screen.getByRole('separator', { name })
  handle.setPointerCapture = vi.fn()
  handle.releasePointerCapture = vi.fn()
  return handle
}

test('an editable highlight shows its handles and a colour palette', () => {
  setup()
  expect(screen.getByRole('group', { name: 'Annotation handles' })).toBeInTheDocument()
  expect(screen.getByRole('group', { name: 'Annotation colour' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Delete annotation' })).toBeInTheDocument()
})

test('dragging the move grip and releasing applies the new rect once', () => {
  const { onApply } = setup()
  const grip = grab('Move annotation')
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 170, clientY: 180, pointerId: 1 })
  fireEvent.pointerUp(grip, { clientX: 170, clientY: 180, pointerId: 1 })
  expect(onApply).toHaveBeenCalledTimes(1)
  expect(onApply).toHaveBeenCalledWith({ rect: { x: 120, y: 190, w: 200, h: 60 } })
})

test('resizing past the page edge stays inside the page', () => {
  const { onApply } = setup()
  const handle = grab('Resize width (right)')
  fireEvent.pointerDown(handle, { clientX: 300, clientY: 230, button: 0, pointerId: 1 })
  fireEvent.pointerMove(handle, { clientX: 900, clientY: 230, pointerId: 1 })
  fireEvent.pointerUp(handle, { clientX: 900, clientY: 230, pointerId: 1 })
  const { rect } = onApply.mock.calls[0][0]
  expect(rect.x + rect.w).toBeLessThanOrEqual(600)
})

test('Escape during a drag sends nothing', () => {
  const { onApply } = setup()
  const grip = grab('Move annotation')
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 190, clientY: 190, pointerId: 1 })
  fireEvent.keyDown(window, { key: 'Escape' })
  fireEvent.pointerUp(grip, { clientX: 190, clientY: 190, pointerId: 1 })
  expect(onApply).not.toHaveBeenCalled()
})

test('choosing a palette colour applies only the colour', async () => {
  const { onApply } = setup()
  await userEvent.click(screen.getByRole('button', { name: 'Green' }))
  expect(onApply).toHaveBeenCalledWith({ color: [120, 230, 100] })
})

test('Edit text on a note opens the editor and saves the text', async () => {
  const { onApply } = setup({ subtype: 'Text', contents: 'old' })
  expect(screen.queryByRole('group', { name: 'Annotation handles' })).not.toBeInTheDocument()
  await userEvent.click(screen.getByRole('button', { name: 'Edit text' }))
  const box = screen.getByRole('textbox', { name: 'Note text' })
  expect(box).toHaveValue('old')
  await userEvent.clear(box)
  await userEvent.type(box, 'новый')
  await userEvent.click(screen.getByRole('button', { name: 'Save' }))
  expect(onApply).toHaveBeenCalledWith({ contents: 'новый' })
})

test('free text offers size steppers within 6 to 72, ink offers line width steppers', async () => {
  const free = setup({ subtype: 'FreeText', contents: 'x', fontSize: 12 })
  await userEvent.click(screen.getByRole('button', { name: 'Larger text' }))
  expect(free.onApply).toHaveBeenLastCalledWith({ fontSize: 14 })
  await userEvent.click(screen.getByRole('button', { name: 'Smaller text' }))
  expect(free.onApply).toHaveBeenLastCalledWith({ fontSize: 10 })
  cleanup()
  const limit = setup({ subtype: 'FreeText', contents: 'x', fontSize: 72 })
  expect(screen.getByRole('button', { name: 'Larger text' })).toBeDisabled()
  limit.onApply.mockClear()
  cleanup()
  const ink = setup({ subtype: 'Ink', lineWidth: 2 })
  await userEvent.click(screen.getByRole('button', { name: 'Thicker line' }))
  expect(ink.onApply).toHaveBeenLastCalledWith({ width: 3 })
})

test('an annotation from another tool offers only Delete and says why', async () => {
  const { onApply, onDelete } = setup({ subtype: 'Stamp', editable: false })
  expect(screen.queryByRole('separator')).toBeNull()
  expect(screen.queryByRole('group', { name: 'Annotation colour' })).toBeNull()
  expect(screen.getByText(/another tool/i)).toBeInTheDocument()
  await userEvent.click(screen.getByRole('button', { name: 'Delete annotation' }))
  expect(onDelete).toHaveBeenCalledTimes(1)
  expect(onApply).not.toHaveBeenCalled()
})

test('nothing is sent while another edit is running', async () => {
  const { onApply } = setup({}, true)
  const grip = grab('Move annotation')
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 190, clientY: 190, pointerId: 1 })
  fireEvent.pointerUp(grip, { clientX: 190, clientY: 190, pointerId: 1 })
  expect(onApply).not.toHaveBeenCalled()
  expect(screen.getByRole('button', { name: 'Green' })).toBeDisabled()
})

test('dragging the line end redirects it while the start stays put', () => {
  const { onApply } = setup({ subtype: 'Line', fromTo: [[120, 220], [270, 220]] }, false, 2)
  const end = screen.getByRole('button', { name: 'Move line end' })
  fireEvent.pointerDown(end, { clientX: 540, clientY: 440, button: 0, pointerId: 1 })
  fireEvent.pointerMove(end, { clientX: 460, clientY: 620, pointerId: 1 })
  expect(onApply).not.toHaveBeenCalled()
  fireEvent.pointerUp(end, { clientX: 460, clientY: 620, pointerId: 1 })
  expect(onApply).toHaveBeenCalledExactlyOnceWith({ fromTo: [[120, 220], [230, 310]] })
})

test('the line start can be nudged with the keyboard', () => {
  const { onApply } = setup({ subtype: 'Line', fromTo: [[120, 220], [270, 220]] })
  fireEvent.keyDown(screen.getByRole('button', { name: 'Move line start' }), { key: 'ArrowUp', shiftKey: true })
  expect(onApply).toHaveBeenCalledExactlyOnceWith({ fromTo: [[120, 210], [270, 220]] })
})

test('Escape cancels an endpoint drag and restores the original handle', () => {
  const { onApply } = setup({ subtype: 'Line', fromTo: [[120, 220], [270, 220]] })
  const end = screen.getByRole('button', { name: 'Move line end' })
  fireEvent.pointerDown(end, { clientX: 270, clientY: 220, button: 0, pointerId: 1 })
  fireEvent.pointerMove(end, { clientX: 230, clientY: 310, pointerId: 1 })
  expect(end).toHaveStyle({ left: '230px', top: '310px' })
  fireEvent.keyDown(window, { key: 'Escape' })
  fireEvent.pointerUp(end, { clientX: 230, clientY: 310, pointerId: 1 })
  expect(end).toHaveStyle({ left: '270px', top: '220px' })
  expect(onApply).not.toHaveBeenCalled()
})
