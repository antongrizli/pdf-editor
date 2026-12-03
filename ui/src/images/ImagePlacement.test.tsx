import { cleanup, fireEvent, render } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import ImagePlacement from './ImagePlacement'

beforeEach(() => vi.stubGlobal('PointerEvent', MouseEvent))
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const page = { widthPt: 600, heightPt: 800 }

function setup(aspect = 0.5) {
  const onPlace = vi.fn()
  const onCancel = vi.fn()
  const { container } = render(<ImagePlacement page={page} scale={2} aspect={aspect} onPlace={onPlace} onCancel={onCancel} />)
  return { onPlace, onCancel, surface: container.querySelector('.image-placement')! }
}

test('a click places a box a third of the page wide with the picture\'s aspect at the clicked point', () => {
  const { onPlace, surface } = setup(0.5)
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 200, clientY: 300 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 200, clientY: 300 })
  expect(onPlace).toHaveBeenCalledTimes(1)
  expect(onPlace).toHaveBeenCalledWith({ x: 100, y: 150, w: 200, h: 100 })
})

test('a drag sets the width and the height follows the aspect', () => {
  const { onPlace, surface } = setup(0.5)
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 100, clientY: 100 })
  fireEvent.pointerMove(surface, { pointerId: 1, clientX: 300, clientY: 130 })
  expect(surface.querySelector('.image-ghost')).not.toBeNull()
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 300, clientY: 130 })
  expect(onPlace).toHaveBeenCalledWith({ x: 50, y: 50, w: 100, h: 50 })
})

test('a box that would leave the page is moved back onto it', () => {
  const { onPlace, surface } = setup(1)
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 1190, clientY: 1590 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 1190, clientY: 1590 })
  const rect = onPlace.mock.calls[0][0]
  expect(rect.x + rect.w).toBeLessThanOrEqual(600)
  expect(rect.y + rect.h).toBeLessThanOrEqual(800)
  expect(rect.x).toBeGreaterThanOrEqual(0)
})

test('a very tall picture is shrunk to fit the page height', () => {
  const { onPlace, surface } = setup(10)
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 100, clientY: 100 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 100, clientY: 100 })
  const rect = onPlace.mock.calls[0][0]
  expect(rect.h).toBeLessThanOrEqual(800)
  expect(rect.h / rect.w).toBeCloseTo(10, 1)
})

test('Escape cancels without placing, and a cancelled pointer places nothing', () => {
  const { onPlace, onCancel, surface } = setup()
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 100, clientY: 100 })
  fireEvent.pointerCancel(surface, { pointerId: 1 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 100, clientY: 100 })
  expect(onPlace).not.toHaveBeenCalled()
  fireEvent.keyDown(window, { key: 'Escape' })
  expect(onCancel).toHaveBeenCalledTimes(1)
})
