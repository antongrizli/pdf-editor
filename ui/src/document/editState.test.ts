import { expect, test } from 'vitest'
import type { DocInfo } from '../api/types'
import { adoptEdit, clampPage } from './editState'

test('clampPage', () => {
  expect(clampPage(5, 3)).toBe(2)
  expect(clampPage(1, 3)).toBe(1)
  expect(clampPage(-1, 3)).toBe(0)
  expect(clampPage(4, 0)).toBe(0)
})

const info = (id: number, revision: number): DocInfo => ({
  id,
  path: '/tmp/a.pdf', title: 'a.pdf',
  pages: [],
  encrypted: false,
  revision,
  dirty: revision > 0,
  canUndo: revision > 0,
  canRedo: false,
})

test('adoptEdit: same doc, newer or equal revision is adopted', () => {
  const next = info(1, 3)
  expect(adoptEdit(info(1, 2), next)).toBe(next)
  const same = info(1, 2)
  expect(adoptEdit(info(1, 2), same)).toBe(same)
})

test('adoptEdit: older revision is rejected (out-of-order response)', () => {
  const prev = info(1, 5)
  expect(adoptEdit(prev, info(1, 4))).toBe(prev)
})

test('adoptEdit: another document is rejected', () => {
  const prev = info(2, 0)
  expect(adoptEdit(prev, info(1, 9))).toBe(prev)
})

test('adoptEdit: nothing open stays nothing open', () => {
  expect(adoptEdit(null, info(1, 1))).toBeNull()
})

test('adoptEdit: a stale clean refresh after save does not overwrite a newer edit', () => {
  // Save completes at revision 2, an edit lands (revision 3, dirty), then the post-save
  // document_info response (revision 2, clean) arrives late: it must be ignored.
  const edited = info(1, 3)
  const staleClean = { ...info(1, 2), dirty: false }
  expect(adoptEdit(edited, staleClean)).toBe(edited)
  // Without a newer edit the refresh is adopted (same revision, now clean).
  expect(adoptEdit(info(1, 2), staleClean)).toBe(staleClean)
})
