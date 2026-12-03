import { expect, test } from 'vitest'
import { resolveNewDocument, toPoints, SIZE_ERROR, PAGES_ERROR } from './pageSizes'

const defaults = {
  size: 'a4' as const, customWidth: '210', customHeight: '297',
  unit: 'mm' as const, orientation: 'portrait' as const, pages: '1',
}

test('presets follow the requested orientation and count', () => {
  expect(resolveNewDocument(defaults)).toEqual({ widthPt: 595.28, heightPt: 841.89, pages: 1 })
  expect(resolveNewDocument({ ...defaults, size: 'letter', orientation: 'landscape', pages: '3' }))
    .toEqual({ widthPt: 792, heightPt: 612, pages: 3 })
  expect(resolveNewDocument({ ...defaults, size: 'legal' })).toEqual({ widthPt: 612, heightPt: 1008, pages: 1 })
  expect(resolveNewDocument({ ...defaults, size: 'a5' })).toEqual({ widthPt: 419.53, heightPt: 595.28, pages: 1 })
})

test('custom sizes convert units and order both sides', () => {
  expect(toPoints(25.4, 'mm')).toBeCloseTo(72)
  expect(toPoints(2, 'in')).toBe(144)
  expect(resolveNewDocument({ ...defaults, size: 'custom', customWidth: '100', customHeight: '50' }))
    .toMatchObject({ widthPt: expect.closeTo(141.73, 2), heightPt: expect.closeTo(283.46, 2) })
})

test('page size and count limits are enforced', () => {
  expect(resolveNewDocument({ ...defaults, size: 'custom', customWidth: '200', customHeight: '200', unit: 'in' }))
    .toEqual({ widthPt: 14400, heightPt: 14400, pages: 1 })
  for (const [customWidth, customHeight, unit] of [
    ['200.01', '10', 'in'], ['1', '100', 'mm'], ['abc', '10', 'mm'], ['', '10', 'mm'],
    ['Infinity', '10', 'mm'], ['-20', '100', 'mm'],
  ] as const) {
    expect(resolveNewDocument({ ...defaults, size: 'custom', customWidth, customHeight, unit }))
      .toEqual({ error: SIZE_ERROR })
  }
  for (const pages of ['0', '501', '2.5', '', '-1', 'NaN']) {
    expect(resolveNewDocument({ ...defaults, pages })).toEqual({ error: PAGES_ERROR })
  }
  expect(resolveNewDocument({ ...defaults, pages: '500' })).toMatchObject({ pages: 500 })
})
