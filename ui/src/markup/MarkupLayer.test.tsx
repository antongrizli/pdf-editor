import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { AnnotationInfo, DocInfo } from '../api/types'
import MarkupLayer from './MarkupLayer'
import { selectText, addMarkup, listAnnotations, deleteAnnotation, listPageObjects, addShape, updateAnnotation } from '../api/ipc'

vi.mock('../api/ipc', () => ({
  selectText: vi.fn(),
  addMarkup: vi.fn(),
  listAnnotations: vi.fn(),
  deleteAnnotation: vi.fn(),
  addNote: vi.fn(), listPageObjects: vi.fn(), reviseImage: vi.fn(), replaceImage: vi.fn(),
  addFreeText: vi.fn(),
  addInk: vi.fn(),
  addShape: vi.fn(),
  updateAnnotation: vi.fn(),
}))

const doc = { id: 1, revision: 4, pages: [{ widthPt: 612, heightPt: 792 }] } as unknown as DocInfo
const RECT = { x: 72, y: 80, w: 30, h: 12 }
const apply = vi.fn(async (edit: () => Promise<DocInfo>) => edit())

beforeEach(() => {
  vi.stubGlobal('PointerEvent', MouseEvent)
  vi.mocked(listAnnotations).mockResolvedValue([])
  vi.mocked(listPageObjects).mockResolvedValue([])
  vi.mocked(selectText).mockResolvedValue({ text: 'Hello', rects: [RECT] })
  vi.mocked(addMarkup).mockResolvedValue({ info: doc, notices: [] } as never)
  vi.mocked(deleteAnnotation).mockResolvedValue(doc)
  apply.mockClear()
})
afterEach(() => { cleanup(); vi.clearAllMocks() })

function layer(tool: 'highlight' | 'underline' | 'strikeout' | 'select' | null, color: [number, number, number] = [255, 235, 0]) {
  return render(<MarkupLayer doc={doc} page={0} scale={2} tool={tool} color={color} applyEdit={apply} />)
}

test('a drag selects text in page points, shows one box per line and applies one highlight on release', async () => {
  const { container } = layer('highlight')
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 148, clientY: 176 })
  fireEvent.pointerMove(surface, { pointerId: 1, clientX: 190, clientY: 176 })
  await waitFor(() => expect(container.querySelectorAll('.markup-selection')).toHaveLength(1))
  expect(selectText).toHaveBeenCalledWith(1, 0, [74, 88], [95, 88])
  const box = container.querySelector('.markup-selection') as HTMLElement
  expect(box.style.left).toBe('144px')
  expect(box.style.top).toBe('160px')
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 190, clientY: 176 })
  await waitFor(() => expect(addMarkup).toHaveBeenCalledTimes(1))
  expect(addMarkup).toHaveBeenCalledWith(1, 0, 4, { kind: 'highlight', color: [255, 235, 0], rects: [RECT] })
  expect(apply).toHaveBeenCalledTimes(1)
  await waitFor(() => expect(container.querySelectorAll('.markup-selection')).toHaveLength(0))
})

test('releasing over no text applies nothing', async () => {
  vi.mocked(selectText).mockResolvedValue({ text: '', rects: [] })
  const { container } = layer('underline', [0, 0, 0])
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 800, clientY: 900 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 900, clientY: 950 })
  await waitFor(() => expect(selectText).toHaveBeenCalled())
  expect(addMarkup).not.toHaveBeenCalled()
  expect(apply).not.toHaveBeenCalled()
})

test('a failing selection query clears the box and never throws', async () => {
  vi.mocked(selectText).mockRejectedValue({ kind: 'Pdfium', message: 'boom' })
  const { container } = layer('strikeout', [220, 0, 0])
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 10, clientY: 10 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 20, clientY: 20 })
  await waitFor(() => expect(selectText).toHaveBeenCalled())
  expect(container.querySelectorAll('.markup-selection')).toHaveLength(0)
  expect(addMarkup).not.toHaveBeenCalled()
})

const existing: AnnotationInfo[] = [
  { id: 41, subtype: 'Highlight', rect: { x: 72, y: 80, w: 30, h: 12 }, color: [255, 235, 0], contents: '', editable: true, fontSize: null, lineWidth: null, fill: null },
]

test('clicking a note in the regular editor shows its contents and allows updating them', async () => {
  vi.mocked(listAnnotations).mockResolvedValue([{
    ...existing[0], subtype: 'Text', contents: 'Call the owner',
  }])
  vi.mocked(updateAnnotation).mockResolvedValue(doc)
  layer(null)
  fireEvent.click(await screen.findByRole('button', { name: 'Text annotation' }))
  expect(screen.getByRole('region', { name: 'Note contents' })).toHaveTextContent('Call the owner')
  fireEvent.click(screen.getByRole('button', { name: 'Edit text' }))
  const editor = screen.getByRole('textbox', { name: 'Note text' })
  expect(editor).toHaveValue('Call the owner')
  fireEvent.change(editor, { target: { value: 'Send an email' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(updateAnnotation).toHaveBeenCalledWith(1, 0, 4, 41, { contents: 'Send an email' }))
})

test('Viewing shows note contents without exposing editing controls', async () => {
  vi.mocked(listAnnotations).mockResolvedValue([{
    ...existing[0], subtype: 'Text', contents: 'A saved note',
  }])
  render(<MarkupLayer doc={doc} page={0} scale={2} tool={null} color={[255, 235, 0]} readOnly applyEdit={apply} />)
  fireEvent.click(await screen.findByRole('button', { name: 'Text annotation' }))
  expect(screen.getByRole('region', { name: 'Note contents' })).toHaveTextContent('A saved note')
  expect(screen.queryByRole('button', { name: 'Edit text' })).not.toBeInTheDocument()
  fireEvent.keyDown(window, { key: 'Delete' })
  expect(deleteAnnotation).not.toHaveBeenCalled()
  const marker = screen.getByRole('button', { name: 'Text annotation' })
  fireEvent.pointerDown(marker, { button: 0, pointerId: 1, clientX: 150, clientY: 168 })
  fireEvent.pointerUp(marker, { pointerId: 1, clientX: 190, clientY: 198 })
  expect(updateAnnotation).not.toHaveBeenCalled()
})

test('dragging the note marker moves it once in page points and keeps its contents open', async () => {
  vi.mocked(listAnnotations).mockResolvedValue([{
    ...existing[0], subtype: 'Text', contents: 'Move this note',
  }])
  vi.mocked(updateAnnotation).mockResolvedValue(doc)
  layer(null)
  const marker = await screen.findByRole('button', { name: 'Text annotation' })
  fireEvent.pointerDown(marker, { button: 0, pointerId: 1, clientX: 150, clientY: 168 })
  fireEvent.pointerMove(marker, { pointerId: 1, clientX: 190, clientY: 198 })
  expect(marker).toHaveStyle({ left: '184px', top: '190px' })
  expect(updateAnnotation).not.toHaveBeenCalled()
  fireEvent.pointerUp(marker, { pointerId: 1, clientX: 190, clientY: 198 })
  fireEvent.click(marker, { detail: 1 })
  await waitFor(() => expect(updateAnnotation).toHaveBeenCalledWith(1, 0, 4, 41, {
    rect: { ...RECT, x: 92, y: 95 },
  }))
  expect(updateAnnotation).toHaveBeenCalledTimes(1)
  expect(screen.getByRole('region', { name: 'Note contents' })).toHaveTextContent('Move this note')
})

test('select mode shows existing annotations; choosing one and pressing Delete removes it', async () => {
  vi.mocked(listAnnotations).mockResolvedValue(existing)
  layer('select')
  const outline = await screen.findByRole('button', { name: 'Highlight annotation' })
  expect(outline).toHaveStyle({ left: '144px', top: '160px', width: '60px', height: '24px' })
  fireEvent.click(outline)
  fireEvent.keyDown(window, { key: 'Delete' })
  await waitFor(() => expect(deleteAnnotation).toHaveBeenCalledWith(1, 0, 4, 41))
  expect(apply).toHaveBeenCalledTimes(1)
})

test('the Delete button on a selected annotation removes it too', async () => {
  vi.mocked(listAnnotations).mockResolvedValue(existing)
  layer('select')
  fireEvent.click(await screen.findByRole('button', { name: 'Highlight annotation' }))
  fireEvent.click(screen.getByRole('button', { name: 'Delete annotation' }))
  await waitFor(() => expect(deleteAnnotation).toHaveBeenCalledWith(1, 0, 4, 41))
})

test('outlines appear only in select mode, and Delete does nothing without a selection', async () => {
  vi.mocked(listAnnotations).mockResolvedValue(existing)
  const { rerender } = layer('highlight')
  expect(screen.queryByRole('button', { name: 'Highlight annotation' })).toBeNull()
  rerender(<MarkupLayer doc={doc} page={0} scale={2} tool="select" color={[0, 0, 0]} applyEdit={apply} />)
  await screen.findByRole('button', { name: 'Highlight annotation' })
  fireEvent.keyDown(window, { key: 'Delete' })
  expect(deleteAnnotation).not.toHaveBeenCalled()
})

test('typing in a text field does not delete the selected annotation', async () => {
  vi.mocked(listAnnotations).mockResolvedValue(existing)
  render(<><input aria-label="note" /><MarkupLayer doc={doc} page={0} scale={2} tool="select" color={[0, 0, 0]} applyEdit={apply} /></>)
  fireEvent.click(await screen.findByRole('button', { name: 'Highlight annotation' }))
  fireEvent.keyDown(screen.getByLabelText('note'), { key: 'Backspace' })
  expect(deleteAnnotation).not.toHaveBeenCalled()
})

test('a second drag during an edit that is still running starts nothing', async () => {
  let finish: (info: DocInfo) => void = () => {}
  const slow = vi.fn(() => new Promise<DocInfo>((resolve) => { finish = resolve }))
  const { container } = render(<MarkupLayer doc={doc} page={0} scale={2} tool="highlight" color={[255, 235, 0]} applyEdit={slow as never} />)
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 148, clientY: 176 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 190, clientY: 176 })
  await waitFor(() => expect(slow).toHaveBeenCalledTimes(1))
  vi.mocked(selectText).mockClear()
  fireEvent.pointerDown(surface, { button: 0, pointerId: 2, clientX: 148, clientY: 176 })
  fireEvent.pointerUp(surface, { pointerId: 2, clientX: 190, clientY: 176 })
  expect(selectText).not.toHaveBeenCalled()
  expect(slow).toHaveBeenCalledTimes(1)
  finish(doc)
  await waitFor(() => {
    fireEvent.pointerDown(surface, { button: 0, pointerId: 3, clientX: 148, clientY: 176 })
    expect(selectText).toHaveBeenCalled()
  })
})

test('a cancelled pointer drops the drag and its selection boxes', async () => {
  const { container } = layer('highlight')
  const surface = container.querySelector('.markup-layer')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 148, clientY: 176 })
  fireEvent.pointerMove(surface, { pointerId: 1, clientX: 190, clientY: 176 })
  await waitFor(() => expect(container.querySelectorAll('.markup-selection')).toHaveLength(1))
  fireEvent.pointerCancel(surface, { pointerId: 1 })
  expect(container.querySelectorAll('.markup-selection')).toHaveLength(0)
  vi.mocked(selectText).mockClear()
  fireEvent.pointerMove(surface, { pointerId: 1, clientX: 200, clientY: 176 })
  expect(selectText).not.toHaveBeenCalled()
  expect(addMarkup).not.toHaveBeenCalled()
})

test('choosing a colour on a selected annotation updates it, and the selection survives the new revision', async () => {
  const { updateAnnotation } = await import('../api/ipc')
  vi.mocked(updateAnnotation).mockResolvedValue(doc)
  vi.mocked(listAnnotations).mockResolvedValue([{ ...existing[0], fontSize: null, lineWidth: null, fill: null }])
  const view = render(<MarkupLayer doc={doc} page={0} scale={2} tool="select" color={[0, 0, 0]} applyEdit={apply} />)
  fireEvent.click(await screen.findByRole('button', { name: 'Highlight annotation' }))
  fireEvent.click(screen.getByRole('button', { name: 'Green' }))
  await waitFor(() => expect(updateAnnotation).toHaveBeenCalledWith(1, 0, 4, 41, { color: [120, 230, 100] }))
  view.rerender(<MarkupLayer doc={{ ...doc, revision: 5 }} page={0} scale={2} tool="select" color={[0, 0, 0]} applyEdit={apply} />)
  expect(await screen.findByRole('group', { name: 'Annotation colour' })).toBeInTheDocument()
})

test('a failed move leaves the handles on the annotation, not on the dragged preview', async () => {
  const { updateAnnotation } = await import('../api/ipc')
  vi.mocked(updateAnnotation).mockRejectedValue({ kind: 'Stale' })
  vi.mocked(listAnnotations).mockResolvedValue([{ ...existing[0], fontSize: null, lineWidth: null, fill: null }])
  const failing = vi.fn(async (edit: () => Promise<DocInfo>) => { try { return await edit() } catch { return null } })
  render(<MarkupLayer doc={doc} page={0} scale={1} tool="select" color={[0, 0, 0]} applyEdit={failing as never} />)
  fireEvent.click(await screen.findByRole('button', { name: 'Highlight annotation' }))
  const grip = screen.getByRole('separator', { name: 'Move annotation' })
  grip.setPointerCapture = vi.fn()
  grip.releasePointerCapture = vi.fn()
  fireEvent.pointerDown(grip, { clientX: 80, clientY: 85, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 180, clientY: 85, pointerId: 1 })
  fireEvent.pointerUp(grip, { clientX: 180, clientY: 85, pointerId: 1 })
  await waitFor(() => expect(updateAnnotation).toHaveBeenCalledTimes(1))
  await waitFor(() => expect(screen.getByRole('group', { name: 'Annotation handles' })).toHaveStyle({ left: '72px' }))
})

test('the select tool also shows the images added to the page', async () => {
  vi.mocked(listPageObjects).mockResolvedValue([{ id: 'abcdef0123456789', kind: 'image', ours: true, editable: true, reason: null, rect: { x: 10, y: 20, w: 100, h: 50 } }])
  layer('select')
  expect(await screen.findByRole('button', { name: 'Image' })).toBeInTheDocument()
})

test('an arrow drag keeps its endpoint order in page points and a cancelled drag creates nothing', async () => {
  vi.mocked(addShape).mockResolvedValue({ info: { ...doc, revision: 5 }, notices: [] })
  const { container } = render(<MarkupLayer doc={doc} page={0} scale={2} tool="arrow" color={[0, 0, 0]} applyEdit={apply} />)
  const surface = container.querySelector('.shape-gesture')!
  fireEvent.pointerDown(surface, { button: 0, clientX: 180, clientY: 160 })
  fireEvent.pointerCancel(surface)
  fireEvent.pointerUp(surface, { clientX: 60, clientY: 40 })
  expect(addShape).not.toHaveBeenCalled()
  fireEvent.pointerDown(surface, { button: 0, clientX: 180, clientY: 160 })
  fireEvent.pointerMove(surface, { clientX: 60, clientY: 40 })
  fireEvent.pointerUp(surface, { clientX: 60, clientY: 40 })
  await waitFor(() => expect(addShape).toHaveBeenCalledWith(1, 0, 4, {
    kind: 'arrow', rect: { x: 30, y: 20, w: 60, h: 60 },
    fromTo: [[90, 80], [30, 20]], stroke: [0, 0, 0], width: 2,
  }))
})

test('a Shift-drag selects the new square and exposes its fill adjustment', async () => {
  const revised = { ...doc, revision: 5 }
  const square: AnnotationInfo = {
    ...existing[0], id: 42, subtype: 'Square', rect: { x: 20, y: 30, w: 40, h: 40 },
    fill: [120, 200, 255], lineWidth: 3,
  }
  vi.mocked(addShape).mockResolvedValue({ info: revised, notices: [] })
  vi.mocked(listAnnotations).mockImplementation(async (_doc, _page, revision) => revision === 5 ? [square] : [])
  vi.mocked(updateAnnotation).mockResolvedValue({ ...revised, revision: 6 })
  const props = { page: 0, scale: 2, tool: 'rectangle' as const, color: [0, 0, 0] as [number, number, number], applyEdit: apply }
  const { container, rerender } = render(<MarkupLayer doc={doc} {...props} />)
  const surface = container.querySelector('.shape-gesture')!
  fireEvent.pointerDown(surface, { button: 0, clientX: 40, clientY: 60 })
  fireEvent.pointerUp(surface, { clientX: 40, clientY: 60 })
  expect(addShape).not.toHaveBeenCalled()
  fireEvent.pointerDown(surface, { button: 0, clientX: 40, clientY: 60 })
  fireEvent.pointerUp(surface, { clientX: 120, clientY: 160, shiftKey: true })
  await waitFor(() => expect(addShape).toHaveBeenCalledWith(1, 0, 4,
    expect.objectContaining({ rect: square.rect })))
  await waitFor(() => expect(listAnnotations).toHaveBeenCalledWith(1, 0, 5))
  rerender(<MarkupLayer doc={revised} {...props} />)
  const fill = await screen.findByRole('button', { name: 'Fill' })
  expect(fill).toHaveAttribute('aria-pressed', 'true')
  fireEvent.click(fill)
  await waitFor(() => expect(updateAnnotation).toHaveBeenCalledWith(1, 0, 5, 42, { noFill: true }))
})

test('a wide stroke leaves a visible preview for a small ellipse', () => {
  const { container } = render(<MarkupLayer doc={doc} page={0} scale={1} tool="ellipse"
    color={[0, 0, 0]} shapeWidth={20} applyEdit={apply} />)
  const surface = container.querySelector('.shape-gesture')!
  fireEvent.pointerDown(surface, { button: 0, clientX: 100, clientY: 100 })
  fireEvent.pointerMove(surface, { clientX: 112, clientY: 112 })
  expect(Number(container.querySelector('ellipse')?.getAttribute('rx'))).toBeGreaterThan(0)
})

test('overlapping hit targets follow paint tiers and switching to an annotation clears the object selection', async () => {
  const rect = existing[0].rect
  vi.mocked(listAnnotations).mockResolvedValue(existing)
  vi.mocked(listPageObjects).mockResolvedValue([
    { id: 'foreign:1', kind: 'path', rect, ours: false, editable: true, reason: null },
    { id: 'abcdef0123456789', kind: 'image', rect, ours: true, editable: true, reason: null },
    { id: 'foreign:2', kind: 'image', rect, ours: false, editable: true, reason: null },
  ])
  layer('select')
  const foreign = await screen.findByRole('button', { name: 'Existing image' })
  const owned = screen.getByRole('button', { name: 'Image' })
  const annotation = screen.getByRole('button', { name: 'Highlight annotation' })
  expect(foreign.compareDocumentPosition(owned) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  expect(owned.compareDocumentPosition(annotation) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  fireEvent.click(foreign)
  expect(screen.getByRole('group', { name: 'Image handles' })).toBeInTheDocument()
  fireEvent.click(annotation)
  expect(screen.queryByRole('group', { name: 'Image handles' })).not.toBeInTheDocument()
  expect(screen.getByRole('group', { name: 'Annotation handles' })).toBeInTheDocument()
})
