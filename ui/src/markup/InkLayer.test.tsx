import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import InkLayer from './InkLayer'

beforeEach(() => vi.stubGlobal('PointerEvent', MouseEvent))
afterEach(cleanup)

function setup() {
  const onDone = vi.fn()
  const onCancel = vi.fn()
  const { container } = render(<InkLayer scale={2} color={[220, 0, 0]} width={2} onDone={onDone} onCancel={onCancel} />)
  return { onDone, onCancel, surface: container.querySelector('.ink-layer')! }
}

function stroke(surface: Element, id: number, points: [number, number][]) {
  fireEvent.pointerDown(surface, { button: 0, pointerId: id, clientX: points[0][0], clientY: points[0][1] })
  for (const [x, y] of points.slice(1)) fireEvent.pointerMove(surface, { pointerId: id, clientX: x, clientY: y })
  const [x, y] = points[points.length - 1]
  fireEvent.pointerUp(surface, { pointerId: id, clientX: x, clientY: y })
}

test('a pointer path becomes one stroke in page points and Done sends it', () => {
  const { onDone, surface } = setup()
  stroke(surface, 1, [[20, 40], [30, 50], [40, 60]])
  fireEvent.click(screen.getByRole('button', { name: 'Done' }))
  expect(onDone).toHaveBeenCalledTimes(1)
  expect(onDone).toHaveBeenCalledWith([[[10, 20], [15, 25], [20, 30]]])
})

test('two strokes then Done make one drawing', () => {
  const { onDone, surface } = setup()
  stroke(surface, 1, [[20, 40], [40, 60]])
  stroke(surface, 2, [[100, 100], [120, 140]])
  fireEvent.click(screen.getByRole('button', { name: 'Done' }))
  expect(onDone).toHaveBeenCalledTimes(1)
  expect(onDone.mock.calls[0][0]).toHaveLength(2)
})

test('Enter finishes and Escape cancels everything', () => {
  const first = setup()
  stroke(first.surface, 1, [[20, 40], [40, 60]])
  fireEvent.keyDown(window, { key: 'Enter' })
  expect(first.onDone).toHaveBeenCalledTimes(1)
  cleanup()
  const second = setup()
  stroke(second.surface, 1, [[20, 40], [40, 60]])
  fireEvent.keyDown(window, { key: 'Escape' })
  expect(second.onCancel).toHaveBeenCalledTimes(1)
  expect(second.onDone).not.toHaveBeenCalled()
})

test('a single click makes a one-point stroke', () => {
  const { onDone, surface } = setup()
  stroke(surface, 1, [[10, 10]])
  fireEvent.click(screen.getByRole('button', { name: 'Done' }))
  expect(onDone).toHaveBeenCalledWith([[[5, 5]]])
})

test('a cancelled pointer drops the stroke in progress, and Done is hidden without strokes', () => {
  const { onDone, surface } = setup()
  expect(screen.queryByRole('button', { name: 'Done' })).toBeNull()
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 20, clientY: 40 })
  fireEvent.pointerMove(surface, { pointerId: 1, clientX: 30, clientY: 50 })
  fireEvent.pointerCancel(surface, { pointerId: 1 })
  expect(screen.queryByRole('button', { name: 'Done' })).toBeNull()
  fireEvent.keyDown(window, { key: 'Enter' })
  expect(onDone).not.toHaveBeenCalled()
})

test('Done clears the drawing so it cannot be sent twice', () => {
  const { onDone, surface } = setup()
  stroke(surface, 1, [[20, 40], [40, 60]])
  fireEvent.click(screen.getByRole('button', { name: 'Done' }))
  expect(onDone).toHaveBeenCalledTimes(1)
  expect(screen.queryByRole('button', { name: 'Done' })).toBeNull()
  fireEvent.keyDown(window, { key: 'Enter' })
  expect(onDone).toHaveBeenCalledTimes(1)
})
