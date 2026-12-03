import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { PageImage } from '../api/types'
import ImageAdjust from './ImageAdjust'

beforeEach(() => vi.stubGlobal('PointerEvent', MouseEvent))
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const page = { widthPt: 600, heightPt: 800 }
const image: PageImage = { id: 'abcdef0123456789', page: 0, rect: { x: 100, y: 200, w: 200, h: 100 }, rotation: 0 }

function setup(busy = false) {
  const onApply = vi.fn()
  const onReplace = vi.fn()
  const onDelete = vi.fn()
  const view = render(<ImageAdjust image={image} page={page} scale={1} busy={busy} onApply={onApply} onReplace={onReplace} onDelete={onDelete} />)
  return { onApply, onReplace, onDelete, view }
}

function grab(name: string) {
  const handle = screen.getByRole('separator', { name })
  handle.setPointerCapture = vi.fn()
  handle.releasePointerCapture = vi.fn()
  return handle
}

test('the handles and the Replace and Delete buttons are shown', () => {
  setup()
  expect(screen.getByRole('group', { name: 'Image handles' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Replace image' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Delete image' })).toBeInTheDocument()
})

test('dragging the move grip and releasing applies the new rect once', () => {
  const { onApply } = setup()
  const grip = grab('Move image')
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 170, clientY: 180, pointerId: 1 })
  fireEvent.pointerUp(grip, { clientX: 170, clientY: 180, pointerId: 1 })
  expect(onApply).toHaveBeenCalledTimes(1)
  expect(onApply).toHaveBeenCalledWith({ x: 120, y: 190, w: 200, h: 100 })
})

test('resizing keeps the aspect ratio, and holding Shift releases it', () => {
  const locked = setup()
  const handle = grab('Resize width (right)')
  fireEvent.pointerDown(handle, { clientX: 300, clientY: 250, button: 0, pointerId: 1 })
  fireEvent.pointerMove(handle, { clientX: 340, clientY: 250, pointerId: 1 })
  fireEvent.pointerUp(handle, { clientX: 340, clientY: 250, pointerId: 1 })
  const rect = locked.onApply.mock.calls[0][0]
  expect(rect.w).toBeCloseTo(240, 0)
  expect(rect.w / rect.h).toBeCloseTo(2, 1)
  cleanup()
  const free = setup()
  fireEvent.keyDown(window, { key: 'Shift' })
  const right = grab('Resize width (right)')
  fireEvent.pointerDown(right, { clientX: 300, clientY: 250, button: 0, pointerId: 1 })
  fireEvent.pointerMove(right, { clientX: 340, clientY: 250, pointerId: 1 })
  fireEvent.pointerUp(right, { clientX: 340, clientY: 250, pointerId: 1 })
  expect(free.onApply).toHaveBeenCalledWith({ x: 100, y: 200, w: 240, h: 100 })
})

test('Escape during a drag sends nothing', () => {
  const { onApply } = setup()
  const grip = grab('Move image')
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 190, clientY: 190, pointerId: 1 })
  fireEvent.keyDown(window, { key: 'Escape' })
  fireEvent.pointerUp(grip, { clientX: 190, clientY: 190, pointerId: 1 })
  expect(onApply).not.toHaveBeenCalled()
})

test('choosing a file for Replace hands it over once', async () => {
  const { onReplace, view } = setup()
  const input = view.container.querySelector('input[type="file"]') as HTMLInputElement
  expect(input.accept).toMatch(/image\/png/)
  const file = new File([new Uint8Array(4)], 'b.png', { type: 'image/png' })
  await userEvent.upload(input, file)
  expect(onReplace).toHaveBeenCalledTimes(1)
  expect(onReplace).toHaveBeenCalledWith(file)
})

test('Delete removes the image by button or key, but not while typing', async () => {
  const { onDelete } = setup()
  await userEvent.click(screen.getByRole('button', { name: 'Delete image' }))
  expect(onDelete).toHaveBeenCalledTimes(1)
  fireEvent.keyDown(window, { key: 'Delete' })
  expect(onDelete).toHaveBeenCalledTimes(2)
  cleanup()
  const typed = setup()
  render(<input aria-label="note" />)
  fireEvent.keyDown(screen.getByLabelText('note'), { key: 'Backspace' })
  expect(typed.onDelete).not.toHaveBeenCalled()
})

test('nothing is sent while another edit is running', async () => {
  const { onApply, onReplace, onDelete } = setup(true)
  const grip = grab('Move image')
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 190, clientY: 190, pointerId: 1 })
  fireEvent.pointerUp(grip, { clientX: 190, clientY: 190, pointerId: 1 })
  expect(onApply).not.toHaveBeenCalled()
  expect(screen.getByRole('button', { name: 'Replace image' })).toBeDisabled()
  expect(screen.getByRole('button', { name: 'Delete image' })).toBeDisabled()
  fireEvent.keyDown(window, { key: 'Delete' })
  expect(onDelete).not.toHaveBeenCalled()
  expect(onReplace).not.toHaveBeenCalled()
})
