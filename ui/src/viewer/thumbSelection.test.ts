import { expect, test } from 'vitest'
import { isNoopMove, moveDestination, nextSelection, thumbDropIndex } from './thumbSelection'

const plain = { meta: false, shift: false }
const meta = { meta: true, shift: false }
const shift = { meta: false, shift: true }

test('plain click selects only that page and anchors there', () => {
  expect(nextSelection([], 2, plain, null)).toEqual({ selected: [2], anchor: 2 })
  expect(nextSelection([1, 3, 4], 2, plain, 1)).toEqual({ selected: [2], anchor: 2 })
})

test('cmd-click toggles and moves the anchor', () => {
  expect(nextSelection([2], 5, meta, 2)).toEqual({ selected: [2, 5], anchor: 5 })
  expect(nextSelection([2, 5], 5, meta, 5).selected).toEqual([2])
  expect(nextSelection([5], 2, meta, 5)).toEqual({ selected: [2, 5], anchor: 2 })
})

test('shift-click selects the anchor..clicked range, replacing the selection', () => {
  expect(nextSelection([2], 5, shift, 2)).toEqual({ selected: [2, 3, 4, 5], anchor: 2 })
  expect(nextSelection([4], 1, shift, 4).selected).toEqual([1, 2, 3, 4])
  expect(nextSelection([0, 9], 3, shift, 2)).toEqual({ selected: [2, 3], anchor: 2 })
})

test('shift-click without an anchor behaves like a plain click', () => {
  expect(nextSelection([], 3, shift, null)).toEqual({ selected: [3], anchor: 3 })
})

test('moveDestination subtracts selected pages below the insertion point', () => {
  expect(moveDestination([0], 3)).toBe(2)
  expect(moveDestination([0, 2], 2)).toBe(1)
  expect(moveDestination([3], 0)).toBe(0)
  expect(moveDestination([1, 2], 4)).toBe(2) // 4 pages, drop at the end: to == count - len
})

test('isNoopMove is true only for a contiguous selection already at `to`', () => {
  expect(isNoopMove([2, 3], 2)).toBe(true)
  expect(isNoopMove([2, 3], 1)).toBe(false)
  expect(isNoopMove([1, 3], 1)).toBe(false) // non-contiguous: gathering them is a real move
  expect(isNoopMove([], 0)).toBe(true)
})

function makeStrip() {
  const nav = document.createElement('nav')
  nav.className = 'thumbnails'
  nav.dataset.count = '3'
  const thumbs = Array.from({ length: 3 }, (_, i) => {
    const thumb = document.createElement('button')
    thumb.dataset.page = String(i)
    thumb.getBoundingClientRect = () => new DOMRect(0, i * 200, 160, 200)
    thumb.append(document.createElement('img'))
    nav.append(thumb)
    return thumb
  })
  return { nav, thumbs }
}

test('thumbDropIndex: upper half is before, lower half is after', () => {
  const { thumbs } = makeStrip()
  expect(thumbDropIndex(thumbs[1], 250)).toBe(1)
  expect(thumbDropIndex(thumbs[1], 350)).toBe(2)
  expect(thumbDropIndex(thumbs[2].querySelector('img'), 550)).toBe(3)
})

test('thumbDropIndex: empty strip area is the end, outside is null', () => {
  const { nav } = makeStrip()
  expect(thumbDropIndex(nav, 900)).toBe(3)
  expect(thumbDropIndex(document.body, 10)).toBeNull()
  expect(thumbDropIndex(null, 10)).toBeNull()
})
