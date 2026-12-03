import { invoke } from '@tauri-apps/api/core'
import { expect, test, vi } from 'vitest'
import { editTextBlock, listFontFamilies, previewTextLayout } from './api/ipc'
import { describeError } from './errors'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

test('describes a stale edit', () => {
  expect(describeError({ kind: 'Stale' })).toBe('The page changed while you were editing, so the edit was not applied.')
})

test('a cancelled run has no message', () => {
  expect(describeError({ kind: 'Cancelled' })).toBe('')
})

test('describes a text read-back mismatch', () => {
  expect(describeError({ kind: 'TextReadBack' })).toBe('The PDF did not preserve the edited text, so the edit was not applied.')
})

test('sends an edit and its source revision to Tauri', async () => {
  const content = { type: 'doc', content: [{ type: 'paragraph' }] }
  const outcome = { info: { revision: 8 }, notices: [] }
  vi.mocked(invoke).mockResolvedValueOnce(outcome)

  await expect(editTextBlock(2, 0, 3, 7, content)).resolves.toBe(outcome)
  expect(invoke).toHaveBeenLastCalledWith('edit_text_block', { doc: 2, page: 0, block: 3, revision: 7, content, frame: null })
})

test('sends a layout preview request and returns its result', async () => {
  const content = { type: 'doc', content: [{ type: 'paragraph' }] }
  const preview = { rect: { x: 2, y: 4, w: 15, h: 18 }, overlaps: [], exceedsPage: false, notices: [] }
  vi.mocked(invoke).mockResolvedValueOnce(preview)

  await expect(previewTextLayout(2, 0, 3, 7, content)).resolves.toBe(preview)
  expect(invoke).toHaveBeenLastCalledWith('preview_text_layout', { doc: 2, page: 0, block: 3, revision: 7, content, frame: null })
})

test('asks Tauri for font families', async () => {
  const families = ['Noto Sans']
  vi.mocked(invoke).mockResolvedValueOnce(families)

  await expect(listFontFamilies()).resolves.toBe(families)
  expect(invoke).toHaveBeenLastCalledWith('list_font_families')
})
