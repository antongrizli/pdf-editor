import { invoke } from '@tauri-apps/api/core'
import { expect, test, vi } from 'vitest'
import { placeSignature } from './ipc'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

const rect = { x: 72, y: 100, w: 120, h: 40 }

test('placeSignature sends the PNG as a plain byte array with the page, revision and rect', async () => {
  vi.mocked(invoke).mockResolvedValue({ info: {}, notices: [] })
  await placeSignature(3, 1, 7, rect, new Uint8Array([137, 80, 78, 71]))
  expect(invoke).toHaveBeenLastCalledWith('place_signature', {
    doc: 3,
    page: 1,
    revision: 7,
    rect,
    png: [137, 80, 78, 71],
  })
})

test('an image over 25 MB is refused before it is copied into an array or sent', async () => {
  vi.mocked(invoke).mockClear()
  const big = new Uint8Array(25 * 1024 * 1024 + 1)
  const spy = vi.spyOn(Array, 'from')
  await expect(placeSignature(3, 0, 0, rect, big)).rejects.toEqual({
    kind: 'InvalidRequest',
    message: 'the image is larger than 25 MB',
  })
  expect(spy).not.toHaveBeenCalled()
  expect(invoke).not.toHaveBeenCalled()
  spy.mockRestore()
})
