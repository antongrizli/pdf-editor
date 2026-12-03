import { expect, test } from 'vitest'
import { collapseGroups } from './overflow'

test.each([
  [900, [false, false, false, false]],
  [714, [false, false, false, false]],
  [713, [false, false, false, true]],
  [646, [false, false, false, true]],
  [645, [false, false, true, true]],
  [200, [true, true, true, true]],
  [Infinity, [false, false, false, false]],
] as const)('collapses rightmost groups at %s px', (width, expected) => {
  expect(collapseGroups([230, 90, 270, 100], width)).toEqual(expected)
})

test('handles empty and single-group toolbars', () => {
  expect(collapseGroups([], 0)).toEqual([])
  expect(collapseGroups([300], 299)).toEqual([true])
})
