import { Channel, invoke } from '@tauri-apps/api/core'
import { afterEach, expect, test, vi } from 'vitest'
import { cancelCompress, closeCompressPreview, compressPreview, saveCompressedCopy } from './ipc'
import type { CompressProgress, Target } from './types'

vi.mock('@tauri-apps/api/core', async (importOriginal) => ({
  ...await importOriginal<typeof import('@tauri-apps/api/core')>(),
  invoke: vi.fn(),
}))
afterEach(() => vi.unstubAllGlobals())

test('compressPreview passes a channel and forwards progress messages', async () => {
  vi.stubGlobal('__TAURI_INTERNALS__', { transformCallback: () => 1 })
  const target: Target = { kind: 'percent', value: 50 }
  const onProgress = vi.fn()
  await compressPreview(3, target, onProgress)

  expect(invoke).toHaveBeenLastCalledWith('compress_preview', {
    doc: 3,
    target,
    onProgress: expect.any(Channel),
  })
  const args = vi.mocked(invoke).mock.lastCall?.[1] as { onProgress: Channel<CompressProgress> }
  args.onProgress.onmessage({ stage: 'lossless' })
  expect(onProgress).toHaveBeenCalledWith({ stage: 'lossless' })
})

test('preview lifecycle commands use the source id and save uses the exact destination', async () => {
  await cancelCompress(3)
  expect(invoke).toHaveBeenLastCalledWith('cancel_compress', { doc: 3 })
  await closeCompressPreview(3)
  expect(invoke).toHaveBeenLastCalledWith('close_compress_preview', { doc: 3 })
  const outcome = { path: '/p/Form (compressed).pdf', backup: null, encryptionDropped: false }
  vi.mocked(invoke).mockResolvedValueOnce(outcome)
  await expect(saveCompressedCopy(3, 4, outcome.path)).resolves.toEqual(outcome)
  expect(invoke).toHaveBeenLastCalledWith('save_compressed_copy', { doc: 3, preview: 4, dest: outcome.path })
})

test('smaller copy opts in on the existing preview command and receives page progress', async () => {
  vi.stubGlobal('__TAURI_INTERNALS__', { transformCallback: () => 1 })
  const target: Target = { kind: 'maxBytes', value: 1048576 }
  const onProgress = vi.fn()
  await compressPreview(3, target, onProgress, true)

  expect(invoke).toHaveBeenLastCalledWith('compress_preview', {
    doc: 3,
    target,
    onProgress: expect.any(Channel),
    smallerCopy: true,
  })
  const args = vi.mocked(invoke).mock.lastCall?.[1] as { onProgress: Channel<CompressProgress> }
  args.onProgress.onmessage({ stage: 'rasterize', page: 0 })
  expect(onProgress).toHaveBeenCalledWith({ stage: 'rasterize', page: 0 })
})
