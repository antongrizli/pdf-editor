import { invoke } from '@tauri-apps/api/core'
import { beforeEach, expect, test, vi } from 'vitest'
import { addFreeText, addInk, addNote, addShape, updateAnnotation } from './ipc'
import type { FreeTextSpec, InkSpec, NoteSpec, ShapeSpec } from './types'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

beforeEach(() => vi.mocked(invoke).mockReset())

const note: NoteSpec = { point: [200, 300], contents: 'Check', color: [255, 235, 0] }
const free: FreeTextSpec = { rect: { x: 100, y: 100, w: 200, h: 40 }, contents: 'Hello', color: [0, 0, 0], fontSize: 12 }
const ink: InkSpec = { strokes: [[[1, 1], [5, 5]]], color: [220, 0, 0], width: 2 }

test('each creator sends the page, revision and spec under its command name', async () => {
  vi.mocked(invoke).mockResolvedValue({ info: {}, notices: [] })
  await addNote(3, 1, 7, note)
  expect(invoke).toHaveBeenLastCalledWith('add_note', { doc: 3, page: 1, revision: 7, spec: note })
  await addFreeText(3, 1, 7, free)
  expect(invoke).toHaveBeenLastCalledWith('add_free_text', { doc: 3, page: 1, revision: 7, spec: free })
  await addInk(3, 1, 7, ink)
  expect(invoke).toHaveBeenLastCalledWith('add_ink', { doc: 3, page: 1, revision: 7, spec: ink })
})

test('updateAnnotation sends the id and only the patch fields', async () => {
  vi.mocked(invoke).mockResolvedValue({ id: 3 })
  await updateAnnotation(3, 1, 7, 41, { color: [1, 2, 3], contents: 'x' })
  expect(invoke).toHaveBeenLastCalledWith('update_annotation', {
    doc: 3, page: 1, revision: 7, id: 41, patch: { color: [1, 2, 3], contents: 'x' },
  })
})

test('text over 10 000 characters is refused before invoking', async () => {
  const long = 'x'.repeat(10_001)
  await expect(addNote(3, 0, 0, { ...note, contents: long })).rejects.toMatchObject({ kind: 'InvalidRequest' })
  await expect(addFreeText(3, 0, 0, { ...free, contents: long })).rejects.toMatchObject({ kind: 'InvalidRequest' })
  await expect(updateAnnotation(3, 0, 0, 1, { contents: long })).rejects.toMatchObject({ kind: 'InvalidRequest' })
  expect(invoke).not.toHaveBeenCalled()
})

test('ink beyond 64 strokes, 5 000 points in a stroke or 50 000 in total is refused before invoking', async () => {
  const dot: [number, number] = [1, 1]
  await expect(addInk(3, 0, 0, { ...ink, strokes: Array(65).fill([dot, dot]) })).rejects.toMatchObject({ kind: 'InvalidRequest' })
  await expect(addInk(3, 0, 0, { ...ink, strokes: [Array(5001).fill(dot)] })).rejects.toMatchObject({ kind: 'InvalidRequest' })
  await expect(addInk(3, 0, 0, { ...ink, strokes: Array(11).fill(Array(5000).fill(dot)) })).rejects.toMatchObject({ kind: 'InvalidRequest' })
  await expect(addInk(3, 0, 0, { ...ink, strokes: [] })).rejects.toMatchObject({ kind: 'InvalidRequest' })
  expect(invoke).not.toHaveBeenCalled()
})

test('shape IPC preserves endpoint order and can clear the fill', async () => {
  const spec = {
    kind: 'arrow', rect: { x: 10, y: 20, w: 70, h: 0 },
    fromTo: [[80, 20], [10, 20]], stroke: [1, 2, 3], width: 2,
  } satisfies ShapeSpec
  await addShape(3, 1, 7, spec)
  expect(invoke).toHaveBeenLastCalledWith('add_shape', { doc: 3, page: 1, revision: 7, spec })
  await updateAnnotation(3, 1, 7, 41, { noFill: true })
  expect(invoke).toHaveBeenLastCalledWith('update_annotation', { doc: 3, page: 1, revision: 7, id: 41, patch: { noFill: true } })
})
