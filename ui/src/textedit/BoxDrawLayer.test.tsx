import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import BoxDrawLayer from './BoxDrawLayer'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('captures a drag, paints its band, and returns its point rectangle', () => {
  vi.stubGlobal('PointerEvent', MouseEvent)
  const onBox = vi.fn()
  const { container } = render(<BoxDrawLayer page={{ widthPt: 595.28, heightPt: 841.89 }} scale={2} onBox={onBox} />)
  const layer = screen.getByLabelText('Draw a text box')
  layer.setPointerCapture = vi.fn()
  layer.releasePointerCapture = vi.fn()
  fireEvent.pointerDown(layer, { clientX: 400, clientY: 300, button: 0, pointerId: 1 })
  expect(layer.setPointerCapture).toHaveBeenCalled()
  fireEvent.pointerMove(layer, { clientX: 200, clientY: 100, pointerId: 1 })
  expect(container.querySelector('.text-box-band')).toHaveStyle({ left: '200px', top: '100px', width: '200px', height: '200px' })
  fireEvent.pointerUp(layer, { clientX: 200, clientY: 100, pointerId: 1 })
  expect(onBox).toHaveBeenCalledWith({ x: 100, y: 50, w: 100, h: 100 })
  expect(container.querySelector('.text-box-band')).toBeNull()
})
test('pointer cancel discards an unfinished box and the layer does not listen for keys', () => {
  vi.stubGlobal('PointerEvent', MouseEvent)
  const onBox = vi.fn()
  const listen = vi.spyOn(window, 'addEventListener')
  render(<BoxDrawLayer page={{ widthPt: 500, heightPt: 500 }} scale={1} onBox={onBox} />)
  const layer = screen.getByLabelText('Draw a text box')
  fireEvent.pointerDown(layer, { clientX: 20, clientY: 30, button: 0 })
  fireEvent.pointerCancel(layer)
  fireEvent.pointerUp(layer, { clientX: 80, clientY: 90 })
  expect(onBox).not.toHaveBeenCalled()
  expect(listen.mock.calls.filter(([type]) => type === 'keydown')).toEqual([])
  listen.mockRestore()
})
