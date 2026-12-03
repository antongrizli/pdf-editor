import { expect, test } from 'vitest'
import { isEditableTarget, matchShortcut } from './shortcuts'

test.each([
  [{ key: 'z', metaKey: true, shiftKey: false }, false, 'undo'],
  [{ key: 'Z', metaKey: true, shiftKey: true }, false, 'redo'],
  [{ key: 'z', metaKey: true, shiftKey: false }, true, null], // typing in search: native undo
  [{ key: 'z', metaKey: true, shiftKey: true }, true, null],
  [{ key: 's', metaKey: true, shiftKey: true }, true, 'saveAs'],
  [{ key: 'o', metaKey: true, shiftKey: false }, false, 'open'],
  [{ key: 'z', metaKey: false, shiftKey: false }, false, null],
])('matchShortcut(%o, %s) → %s', (e, ed, want) => expect(matchShortcut(e, ed)).toBe(want))

test('key auto-repeat never repeats undo/redo, other shortcuts unaffected', () => {
  expect(matchShortcut({ key: 'z', metaKey: true, shiftKey: false, repeat: true }, false)).toBeNull()
  expect(matchShortcut({ key: 'Z', metaKey: true, shiftKey: true, repeat: true }, false)).toBeNull()
  expect(matchShortcut({ key: 'z', metaKey: true, shiftKey: false, repeat: false }, false)).toBe('undo')
  expect(matchShortcut({ key: 'f', metaKey: true, shiftKey: false, repeat: true }, false)).toBe('find')
})

test('isEditableTarget', () => {
  expect(isEditableTarget(document.createElement('input'))).toBe(true)
  expect(isEditableTarget(document.createElement('textarea'))).toBe(true)
  expect(isEditableTarget(document.createElement('select'))).toBe(true)
  expect(isEditableTarget(document.createElement('button'))).toBe(false)
  const div = document.createElement('div')
  div.setAttribute('contenteditable', 'true')
  expect(isEditableTarget(div)).toBe(true)
  expect(isEditableTarget(null)).toBe(false)
  expect(isEditableTarget(window)).toBe(false)
})

test('Control-Command-S toggles the sidebar without triggering Save, including in an input', () => {
  const combo = { key: 's', metaKey: true, shiftKey: false, ctrlKey: true }
  expect(matchShortcut(combo, false)).toBe('toggleSidebar')
  expect(matchShortcut(combo, true)).toBe('toggleSidebar')
  expect(matchShortcut({ ...combo, shiftKey: true }, false)).toBeNull()
  expect(matchShortcut({ ...combo, key: 'f' }, false)).toBeNull()
  expect(matchShortcut({ ...combo, repeat: true }, false)).toBeNull()
  expect(matchShortcut({ ...combo, metaKey: false }, false)).toBeNull()
})

test('New uses command N without Shift or Control', () => {
  expect(matchShortcut({ key: 'n', metaKey: true, shiftKey: false }, false)).toBe('new')
  expect(matchShortcut({ key: 'n', metaKey: true, shiftKey: true }, false)).toBeNull()
  expect(matchShortcut({ key: 'n', metaKey: true, shiftKey: false, ctrlKey: true }, false)).toBeNull()
})

test('⌘P is the Print shortcut, also while typing in a field', () => {
  expect(matchShortcut({ key: 'p', metaKey: true, shiftKey: false }, false)).toBe('print')
  expect(matchShortcut({ key: 'p', metaKey: true, shiftKey: false }, true)).toBe('print')
  expect(matchShortcut({ key: 'p', metaKey: false, shiftKey: false }, false)).toBeNull()
})
