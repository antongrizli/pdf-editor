import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { DocInfo } from '../api/types'
import MarkupLayer from './MarkupLayer'
import { addFreeText, addInk, addNote, listAnnotations, listPageObjects } from '../api/ipc'

vi.mock('../api/ipc', () => ({
  selectText: vi.fn(), addMarkup: vi.fn(), listAnnotations: vi.fn(), deleteAnnotation: vi.fn(),
  addNote: vi.fn(), listPageObjects: vi.fn(), reviseImage: vi.fn(), replaceImage: vi.fn(), addFreeText: vi.fn(), addInk: vi.fn(), updateAnnotation: vi.fn(),
}))

const doc = { id: 1, revision: 4, pages: [{ widthPt: 612, heightPt: 792 }] } as unknown as DocInfo
const apply = vi.fn(async (edit: () => Promise<DocInfo>) => edit())

beforeEach(() => {
  vi.stubGlobal('PointerEvent', MouseEvent)
  vi.mocked(listAnnotations).mockResolvedValue([])
  vi.mocked(listPageObjects).mockResolvedValue([])
  for (const f of [addNote, addFreeText, addInk]) vi.mocked(f).mockResolvedValue({ info: doc, notices: [] } as never)
  apply.mockClear()
})
afterEach(() => { cleanup(); vi.clearAllMocks() })

type Tool = 'note' | 'freetext' | 'ink'
function layer(tool: Tool, color: [number, number, number], applyEdit = apply) {
  return render(<MarkupLayer doc={doc} page={0} scale={2} tool={tool} color={color} applyEdit={applyEdit as never} />)
}

test('a click with the note tool opens the editor, and saving adds the note at the clicked point', async () => {
  const { container } = layer('note', [255, 235, 0])
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 200, clientY: 300 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 200, clientY: 300 })
  await userEvent.type(await screen.findByRole('textbox', { name: 'Note text' }), 'hi')
  await userEvent.click(screen.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(addNote).toHaveBeenCalledTimes(1))
  expect(addNote).toHaveBeenCalledWith(1, 0, 4, { point: [100, 150], contents: 'hi', color: [255, 235, 0] })
  expect(apply).toHaveBeenCalledTimes(1)
  await waitFor(() => expect(screen.queryByRole('textbox', { name: 'Note text' })).toBeNull())
})

test('cancelling the editor writes nothing', async () => {
  const { container } = layer('note', [255, 235, 0])
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 200, clientY: 300 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 200, clientY: 300 })
  await userEvent.click(await screen.findByRole('button', { name: 'Cancel' }))
  expect(addNote).not.toHaveBeenCalled()
  expect(screen.queryByRole('textbox', { name: 'Note text' })).toBeNull()
})

test('dragging a rectangle with the free-text tool opens the editor for it', async () => {
  const { container } = layer('freetext', [0, 0, 0])
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 200, clientY: 200 })
  fireEvent.pointerMove(surface, { pointerId: 1, clientX: 500, clientY: 260 })
  expect(container.querySelector('.markup-draft')).not.toBeNull()
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 500, clientY: 260 })
  await userEvent.type(await screen.findByRole('textbox', { name: 'Free text' }), 'Hello')
  await userEvent.click(screen.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(addFreeText).toHaveBeenCalledTimes(1))
  expect(addFreeText).toHaveBeenCalledWith(1, 0, 4, { rect: { x: 100, y: 100, w: 150, h: 30 }, contents: 'Hello', color: [0, 0, 0], fontSize: 12 })
})

test('a free-text drag smaller than 24 x 16 points opens nothing', async () => {
  const { container } = layer('freetext', [0, 0, 0])
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 200, clientY: 200 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 230, clientY: 220 })
  expect(screen.queryByRole('textbox')).toBeNull()
})

test('a second click while the first note is still being written is ignored', async () => {
  let finish: (info: DocInfo) => void = () => {}
  const slow = vi.fn(() => new Promise<DocInfo>((resolve) => { finish = resolve }))
  const { container } = layer('note', [255, 235, 0], slow as never)
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 200, clientY: 300 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 200, clientY: 300 })
  await userEvent.click(await screen.findByRole('button', { name: 'Save' }))
  await waitFor(() => expect(slow).toHaveBeenCalledTimes(1))
  fireEvent.pointerDown(surface, { button: 0, pointerId: 2, clientX: 300, clientY: 400 })
  fireEvent.pointerUp(surface, { pointerId: 2, clientX: 300, clientY: 400 })
  expect(screen.queryByRole('textbox', { name: 'Note text' })).toBeNull()
  finish(doc)
})

test('the ink tool collects strokes and Done adds one drawing with the tool colour and width', async () => {
  const { container } = layer('ink', [220, 0, 0])
  const surface = container.querySelector('.ink-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 20, clientY: 40 })
  fireEvent.pointerMove(surface, { pointerId: 1, clientX: 60, clientY: 80 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 60, clientY: 80 })
  fireEvent.click(screen.getByRole('button', { name: 'Done' }))
  await waitFor(() => expect(addInk).toHaveBeenCalledTimes(1))
  expect(addInk).toHaveBeenCalledWith(1, 0, 4, { strokes: [[[10, 20], [30, 40]]], color: [220, 0, 0], width: 2 })
})
