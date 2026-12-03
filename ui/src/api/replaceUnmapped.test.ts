import { invoke } from '@tauri-apps/api/core'
import { expect, test, vi } from 'vitest'
import { replaceUnmappedBlock } from './ipc'

vi.mock('@tauri-apps/api/core', async (importOriginal) => ({
  ...await importOriginal<typeof import('@tauri-apps/api/core')>(),
  invoke: vi.fn(),
}))

test('replaceUnmappedBlock sends the block, its revision and the new content', async () => {
  const content = { type: 'doc' }
  await replaceUnmappedBlock(1, 2, 3, 4, content)
  expect(invoke).toHaveBeenLastCalledWith('replace_unmapped_block', { doc: 1, page: 2, block: 3, revision: 4, content, frame: null })
  const frame = { x: 1, y: 2, w: 30, h: 4 }
  await replaceUnmappedBlock(1, 2, 3, 4, content, frame)
  expect(invoke).toHaveBeenLastCalledWith('replace_unmapped_block', { doc: 1, page: 2, block: 3, revision: 4, content, frame })
})
