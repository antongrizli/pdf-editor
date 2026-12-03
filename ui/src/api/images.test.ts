import { invoke } from '@tauri-apps/api/core'
import { beforeEach, expect, test, vi } from 'vitest'
import { listPageObjects, reviseForeignObject, listPageImages, placeImage, replaceImage, reviseImage } from './ipc'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

const rect = { x: 100, y: 100, w: 120, h: 60 }

beforeEach(() => vi.mocked(invoke).mockReset())

test('the image commands send the page, revision and arguments under their names', async () => {
  vi.mocked(invoke).mockResolvedValue({ info: {}, notices: [] })
  await placeImage(3, 1, 7, rect, new Uint8Array([137, 80, 78, 71]))
  expect(invoke).toHaveBeenLastCalledWith('place_image', { doc: 3, page: 1, revision: 7, rect, bytes: [137, 80, 78, 71] })
  vi.mocked(invoke).mockResolvedValue([])
  await listPageImages(3, 1, 7)
  expect(invoke).toHaveBeenLastCalledWith('list_page_images', { doc: 3, page: 1, revision: 7 })
  vi.mocked(invoke).mockResolvedValue({ id: 3 })
  await reviseImage(3, 1, 7, 'abc', rect)
  expect(invoke).toHaveBeenLastCalledWith('revise_image', { doc: 3, page: 1, revision: 7, id: 'abc', rect })
  await reviseImage(3, 1, 7, 'abc', null)
  expect(invoke).toHaveBeenLastCalledWith('revise_image', { doc: 3, page: 1, revision: 7, id: 'abc', rect: null })
  await replaceImage(3, 1, 7, 'abc', [1, 2, 3])
  expect(invoke).toHaveBeenLastCalledWith('replace_image', { doc: 3, page: 1, revision: 7, id: 'abc', bytes: [1, 2, 3] })
})

test('an image over 25 MB is refused before it is copied into an array or sent', async () => {
  const big = new Uint8Array(25 * 1024 * 1024 + 1)
  const spy = vi.spyOn(Array, 'from')
  await expect(placeImage(3, 0, 0, rect, big)).rejects.toMatchObject({ kind: 'InvalidRequest' })
  await expect(replaceImage(3, 0, 0, 'abc', big)).rejects.toMatchObject({ kind: 'InvalidRequest' })
  expect(spy).not.toHaveBeenCalled()
  expect(invoke).not.toHaveBeenCalled()
  spy.mockRestore()
})

test('foreign editing carries revision identity and the requested change', async () => {
  await listPageObjects(1, 0, 8)
  expect(invoke).toHaveBeenLastCalledWith('list_page_objects', { doc: 1, page: 0, revision: 8 })
  const change = { kind: 'move', dx: -5, dy: 20 } as const
  await reviseForeignObject(1, 0, 8, 'foreign:0', change)
  expect(invoke).toHaveBeenLastCalledWith('revise_foreign_object', { doc: 1, page: 0, revision: 8, id: 'foreign:0', change })
})
