import { invoke } from '@tauri-apps/api/core'
import { expect, test, vi } from 'vitest'
import { deleteSignature, listSignatures, saveSignature } from './ipc'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

test('the signature commands use the expected names and plain byte arrays', async () => {
  vi.mocked(invoke).mockResolvedValue(undefined)
  await listSignatures()
  expect(invoke).toHaveBeenLastCalledWith('list_signatures')
  await saveSignature('Me', 'image', new Uint8Array([1, 2, 3]))
  expect(invoke).toHaveBeenLastCalledWith('save_signature', { name: 'Me', kind: 'image', bytes: [1, 2, 3] })
  await deleteSignature('abc')
  expect(invoke).toHaveBeenLastCalledWith('delete_signature', { id: 'abc' })
})

test('an image over 25 MB is refused before it is copied into an array or sent', async () => {
  vi.mocked(invoke).mockClear()
  const big = new Uint8Array(25 * 1024 * 1024 + 1)
  const spy = vi.spyOn(Array, 'from')
  await expect(saveSignature('Big', 'image', big)).rejects.toEqual({
    kind: 'InvalidRequest',
    message: 'the image is larger than 25 MB',
  })
  expect(spy).not.toHaveBeenCalled()
  expect(invoke).not.toHaveBeenCalled()
  spy.mockRestore()
})
