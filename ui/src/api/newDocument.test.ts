import { invoke } from '@tauri-apps/api/core'
import { expect, test, vi } from 'vitest'
import { insertTextBlock, newDocument, previewTextBox } from './ipc'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

test('newDocument sends dimensions and page count with no path', async () => {
  const info = { id: 1, title: 'Untitled', path: null }
  vi.mocked(invoke).mockResolvedValueOnce(info)
  await expect(newDocument(595.28, 841.89, 2)).resolves.toBe(info)
  expect(invoke).toHaveBeenLastCalledWith('new_document', { widthPt: 595.28, heightPt: 841.89, pages: 2 })
})

test('text box insert and preview send identical geometry and revision', async () => {
  const rect = { x: 72, y: 72, w: 200, h: 40 }
  const content = { type: 'doc', content: [{ type: 'paragraph' }] }
  const outcome = { info: { revision: 3 }, notices: [] }
  vi.mocked(invoke).mockResolvedValueOnce(outcome)
  await expect(insertTextBlock(1, 0, 2, rect, content)).resolves.toBe(outcome)
  expect(invoke).toHaveBeenLastCalledWith('insert_text_block', { doc: 1, page: 0, revision: 2, rect, content })
  const preview = { rect, overlaps: [], exceedsPage: false, notices: [] }
  vi.mocked(invoke).mockResolvedValueOnce(preview)
  await expect(previewTextBox(1, 0, 2, rect, content)).resolves.toBe(preview)
  expect(invoke).toHaveBeenLastCalledWith('preview_text_box', { doc: 1, page: 0, revision: 2, rect, content })
})
