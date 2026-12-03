import { invoke } from '@tauri-apps/api/core'
import { beforeEach, expect, test, vi } from 'vitest'
import { addMarkup, deleteAnnotation, listAnnotations, selectText } from './ipc'
import type { MarkupSpec } from './types'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

const rect = { x: 72, y: 80, w: 30, h: 12 }
const spec: MarkupSpec = { kind: 'highlight', color: [255, 235, 0], rects: [rect] }

beforeEach(() => vi.mocked(invoke).mockReset())

test('selectText sends the page and the two displayed points', async () => {
  vi.mocked(invoke).mockResolvedValue({ text: 'Hello', rects: [rect] })
  await expect(selectText(3, 1, [74, 88], [95, 88])).resolves.toEqual({ text: 'Hello', rects: [rect] })
  expect(invoke).toHaveBeenLastCalledWith('select_text', { doc: 3, page: 1, from: [74, 88], to: [95, 88] })
})

test('addMarkup sends the revision and the spec', async () => {
  vi.mocked(invoke).mockResolvedValue({ info: {}, notices: [] })
  await addMarkup(3, 1, 7, spec)
  expect(invoke).toHaveBeenLastCalledWith('add_markup', { doc: 3, page: 1, revision: 7, spec })
})

test('addMarkup refuses an empty or oversized rectangle list before invoking', async () => {
  await expect(addMarkup(3, 0, 0, { ...spec, rects: [] })).rejects.toMatchObject({ kind: 'InvalidRequest' })
  await expect(addMarkup(3, 0, 0, { ...spec, rects: Array(501).fill(rect) })).rejects.toMatchObject({
    kind: 'InvalidRequest',
  })
  expect(invoke).not.toHaveBeenCalled()
})

test('listAnnotations and deleteAnnotation use the page, revision and annotation id', async () => {
  vi.mocked(invoke).mockResolvedValue([])
  await listAnnotations(3, 2, 9)
  expect(invoke).toHaveBeenLastCalledWith('list_annotations', { doc: 3, page: 2, revision: 9 })
  vi.mocked(invoke).mockResolvedValue({ id: 3 })
  await deleteAnnotation(3, 2, 9, 41)
  expect(invoke).toHaveBeenLastCalledWith('delete_annotation', { doc: 3, page: 2, revision: 9, id: 41 })
})
