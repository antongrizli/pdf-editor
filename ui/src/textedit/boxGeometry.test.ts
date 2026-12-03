import { expect, test } from 'vitest'
import { boxFromPointer } from './boxGeometry'

const page = { widthPt: 595.28, heightPt: 841.89 }

test('a click makes a default-width box at the pointer', () => {
  expect(boxFromPointer({ x: 100, y: 100 }, { x: 101, y: 101 }, 2, page))
    .toEqual({ x: 50, y: 50, w: 240, h: 14.4 })
})
test('a click near the right edge stays on the page', () => {
  expect(boxFromPointer({ x: 1100, y: 100 }, { x: 1100, y: 100 }, 2, page))
    .toEqual({ x: 355.28, y: 50, w: 240, h: 14.4 })
})
test('a reversed drag is normalized', () => {
  expect(boxFromPointer({ x: 400, y: 300 }, { x: 200, y: 100 }, 2, page))
    .toEqual({ x: 100, y: 50, w: 100, h: 100 })
})
test('a drag past the page is clamped', () => {
  const rect = boxFromPointer({ x: 100, y: 100 }, { x: 5000, y: 5000 }, 2, page)
  expect(rect.x + rect.w).toBe(page.widthPt)
  expect(rect.y + rect.h).toBe(page.heightPt)
})
test('a narrow drag grows to the minimum width', () => {
  expect(boxFromPointer({ x: 100, y: 100 }, { x: 110, y: 300 }, 2, page).w).toBe(24)
})
test('tiny pages get a box that fits', () => {
  expect(boxFromPointer({ x: 10, y: 10 }, { x: 10, y: 10 }, 2, { widthPt: 3, heightPt: 3 }))
    .toEqual({ x: 0, y: 0, w: 3, h: 3 })
})
test.each([0, -1, NaN, Infinity])('refuses invalid scale %s', scale => {
  expect(() => boxFromPointer({ x: 0, y: 0 }, { x: 0, y: 0 }, scale, page)).toThrow(RangeError)
})
