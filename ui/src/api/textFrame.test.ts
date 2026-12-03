import { invoke } from '@tauri-apps/api/core'
import { expect, test, vi } from 'vitest'
import { editTextBlock, previewTextLayout } from './ipc'

vi.mock('@tauri-apps/api/core', async (importOriginal) => ({
  ...await importOriginal<typeof import('@tauri-apps/api/core')>(),
  invoke: vi.fn(),
}))

const content = { type: 'doc' }
const frame = { x: 10, y: 20, w: 200, h: 40 }

test('editTextBlock sends a null frame unless one is given', async () => {
  await editTextBlock(1, 0, 2, 3, content)
  expect(invoke).toHaveBeenLastCalledWith('edit_text_block', { doc: 1, page: 0, block: 2, revision: 3, content, frame: null })
  await editTextBlock(1, 0, 2, 3, content, frame)
  expect(invoke).toHaveBeenLastCalledWith('edit_text_block', { doc: 1, page: 0, block: 2, revision: 3, content, frame })
})

test('previewTextLayout sends a null frame unless one is given', async () => {
  await previewTextLayout(1, 0, 2, 3, content)
  expect(invoke).toHaveBeenLastCalledWith('preview_text_layout', { doc: 1, page: 0, block: 2, revision: 3, content, frame: null })
  await previewTextLayout(1, 0, 2, 3, content, frame)
  expect(invoke).toHaveBeenLastCalledWith('preview_text_layout', { doc: 1, page: 0, block: 2, revision: 3, content, frame })
})
