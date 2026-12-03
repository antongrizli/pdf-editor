import { act, renderHook } from '@testing-library/react'
import { beforeEach, expect, test, vi } from 'vitest'
import { commitScanEdit, editTextBlock, insertTextBlock, reconstructScanEdit } from '../api/ipc'
import type { DocInfo, TextBlock } from '../api/types'
import { blockToDoc, toPdfEditorDoc } from './blockDoc'
import { useTextEditing } from './useTextEditing'

vi.mock('../api/ipc', () => ({ commitScanEdit: vi.fn(), editTextBlock: vi.fn(), insertTextBlock: vi.fn(), reconstructScanEdit: vi.fn() }))

const doc: DocInfo = {
  id: 6, path: '/example.pdf', title: 'example.pdf', revision: 4, dirty: false, canUndo: false, canRedo: false, encrypted: false,
  pages: [{ index: 0, widthPt: 500, heightPt: 600, rotationDeg: 0 }],
}
const block: TextBlock = {
  id: 3, page: 0, revision: doc.revision, editable: true, confidence: 1, reasons: [], lineHeightPt: 16,
  rect: { x: 10, y: 20, w: 100, h: 15 },
  content: { paragraphs: [{ kind: { type: 'plain' }, align: 'left', runs: [{ text: 'Before', style: {
    family: 'Noto Sans', cssFamily: '"Noto Sans", sans-serif', sizePt: 12, bold: false,
    italic: false, underline: false, color: '#000000',
  } }] }] },
}
const after = { type: 'doc', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'After' }] }] }

beforeEach(() => vi.resetAllMocks())

function mount() {
  const report = vi.fn()
  const applyEdit = vi.fn(async (edit: () => Promise<DocInfo>, onError?: (error: unknown) => boolean) => {
    try {
      return await edit()
    } catch (error) {
      if (!onError?.(error)) report(error)
      return null
    }
  })
  const { result } = renderHook(() => useTextEditing({ doc, applyEdit, report }))
  act(() => result.current.open(block.page, block))
  return { result, applyEdit, report }
}

test('unchanged content closes the editor without invoking a document edit', async () => {
  const { result, applyEdit } = mount()
  await act(() => result.current.commit(blockToDoc(block)))
  expect(result.current.active).toBeNull()
  expect(applyEdit).not.toHaveBeenCalled()
  expect(editTextBlock).not.toHaveBeenCalled()
})

test('passes the block revision and returns document info to the app with notices', async () => {
  const info = { ...doc, revision: 5, dirty: true, canUndo: true }
  const notices = [{ requested: 'Missing', substitute: 'Noto Sans', message: 'Font substituted.' }]
  vi.mocked(editTextBlock).mockResolvedValue({ info, notices })
  const { result, applyEdit } = mount()
  await act(() => result.current.commit(after))
  expect(editTextBlock).toHaveBeenCalledWith(doc.id, block.page, block.id, block.revision, toPdfEditorDoc(after))
  await expect(applyEdit.mock.results[0].value).resolves.toBe(info)
  expect(result.current.active).toBeNull()
  expect(result.current.notices).toEqual(notices)
})

test('keeps the editor open on failure and closes it on a stale block', async () => {
  const error = { kind: 'InvalidRequest', message: 'Too long' }
  const stale = { kind: 'Stale' }
  vi.mocked(editTextBlock).mockRejectedValueOnce(error).mockRejectedValueOnce(stale)
  const { result, report } = mount()
  await act(() => result.current.commit(after))
  expect(result.current.active?.block).toBe(block)
  expect(report).toHaveBeenLastCalledWith(error)
  await act(() => result.current.commit(after))
  expect(result.current.active).toBeNull()
  expect(report).toHaveBeenLastCalledWith(stale)
})

test('a revision change from outside cancels the overlay with the Stale message', () => {
  const report = vi.fn()
  const applyEdit = vi.fn()
  const { result, rerender } = renderHook(({ current }) => useTextEditing({ doc: current, applyEdit, report }), {
    initialProps: { current: doc as DocInfo | null },
  })
  act(() => result.current.open(block.page, block))
  expect(result.current.active).not.toBeNull()
  rerender({ current: { ...doc, revision: doc.revision + 1, canRedo: true } })
  expect(result.current.active).toBeNull()
  expect(report).toHaveBeenCalledWith({ kind: 'Stale' })

  // Leaving text mode or opening another document closes the block silently.
  report.mockClear()
  rerender({ current: doc })
  act(() => result.current.open(block.page, block))
  rerender({ current: null })
  rerender({ current: { ...doc, revision: doc.revision + 1 } })
  act(() => result.current.open(block.page, { ...block, revision: doc.revision + 1 }))
  rerender({ current: { ...doc, id: doc.id + 1, revision: doc.revision + 2 } })
  expect(result.current.active).toBeNull()
  expect(report).not.toHaveBeenCalled()
})

test('its own commit does not report Stale', async () => {
  const info = { ...doc, revision: 5, dirty: true, canUndo: true }
  vi.mocked(editTextBlock).mockResolvedValue({ info, notices: [] })
  const report = vi.fn()
  let current = doc
  const applyEdit = vi.fn(async (edit: () => Promise<DocInfo>) => {
    current = await edit()
    rerender()
    return current
  })
  const { result, rerender } = renderHook(() => useTextEditing({ doc: current, applyEdit, report }))
  act(() => result.current.open(block.page, block))
  await act(() => result.current.commit(after))
  expect(result.current.active).toBeNull()
  expect(report).not.toHaveBeenCalled()
})


test('drawn boxes commit through insertion with their rectangle and revision', async () => {
  const { result } = mount()
  const rect = { x: 50, y: 60, w: 200, h: 30 }
  act(() => { result.current.cancel() })
  act(() => result.current.openNew(0, rect))
  const notices = [{ requested: 'Missing', substitute: 'Noto Sans', message: 'Substituted' }]
  vi.mocked(insertTextBlock).mockResolvedValue({ info: { ...doc, revision: 5 }, notices })
  await act(() => result.current.commit(after))
  expect(insertTextBlock).toHaveBeenCalledWith(doc.id, 0, doc.revision, rect, toPdfEditorDoc(after))
  expect(editTextBlock).not.toHaveBeenCalled()
  expect(result.current.active).toBeNull()
  expect(result.current.notices).toEqual(notices)
})

test('an empty box draft closes without an edit', async () => {
  const { result, applyEdit } = mount()
  for (const text of ['', '   ', ' ']) {
    act(() => result.current.cancel())
    act(() => result.current.openNew(0, block.rect))
    await act(() => result.current.commit({
      type: 'doc', content: [{ type: 'paragraph', content: text ? [{ type: 'text', text }] : [] }],
    }))
    expect(result.current.active).toBeNull()
  }
  expect(insertTextBlock).not.toHaveBeenCalled()
  expect(applyEdit).not.toHaveBeenCalled()
})

test('a stale box insert closes its draft and reports the error', async () => {
  const { result, report } = mount()
  act(() => result.current.cancel())
  act(() => result.current.openNew(0, block.rect))
  vi.mocked(insertTextBlock).mockRejectedValue({ kind: 'Stale' })
  await act(() => result.current.commit(after))
  expect(result.current.active).toBeNull()
  expect(report).toHaveBeenCalledExactlyOnceWith({ kind: 'Stale' })
})

test('remove empties existing blocks and cancels draft boxes', async () => {
  const { result } = mount()
  vi.mocked(editTextBlock).mockResolvedValue({ info: { ...doc, revision: 5 }, notices: [] })
  await act(() => result.current.remove())
  expect(editTextBlock).toHaveBeenCalledWith(doc.id, block.page, block.id, block.revision, toPdfEditorDoc({
    type: 'doc', content: [{ type: 'paragraph' }],
  }))
  act(() => result.current.openNew(0, block.rect))
  await act(() => result.current.remove())
  expect(result.current.active).toBeNull()
  expect(insertTextBlock).not.toHaveBeenCalled()
})

const scanLine = {
  id: 12, text: 'Распознанная строка', rect: block.rect, frame: { ...block.rect, w: 150 },
  paper: [238, 220, 192] as [number, number, number], sizePt: 13, reason: null,
}

test('commits the native scan line ID and changes only the replacement frame', async () => {
  const { result } = renderHook(() => useTextEditing({
    doc, applyEdit: (edit) => edit(), report: vi.fn(), scanPreparationId: 'prep-1',
  }))
  act(() => { void result.current.openScan(0, 'prep-1', scanLine) })
  expect(result.current.active?.block.content.paragraphs[0].runs[0].text).toBe(scanLine.text)
  expect(result.current.active?.box).toBe(scanLine.frame)
  expect(result.current.active?.block.scanPatch).toBe(scanLine.rect)
  const frame = { ...scanLine.frame, x: 40 }
  vi.mocked(commitScanEdit).mockResolvedValue({ info: { ...doc, revision: 5 }, notices: [] })
  await act(async () => { await result.current.commit(after, undefined, false, frame) })
  expect(commitScanEdit).toHaveBeenCalledWith('prep-1', 12, toPdfEditorDoc(after), frame)
  expect(insertTextBlock).not.toHaveBeenCalled()
})

test('read-only scan lines and scan selections during an open draft cannot start an edit', () => {
  const { result } = renderHook(() => useTextEditing({
    doc, applyEdit: (edit) => edit(), report: vi.fn(), scanPreparationId: 'prep-1',
  }))
  act(() => { void result.current.openScan(0, 'prep-1', { ...scanLine, reason: 'Uneven paper' }) })
  expect(result.current.active).toBeNull()
  act(() => result.current.open(0, block))
  act(() => { void result.current.openScan(0, 'prep-1', scanLine) })
  expect(result.current.active?.block).toBe(block)
})

test('cancelling a scan draft leaves the document untouched', () => {
  const applyEdit = vi.fn()
  const { result } = renderHook(() => useTextEditing({
    doc, applyEdit, report: vi.fn(), scanPreparationId: 'prep-1',
  }))
  act(() => { void result.current.openScan(0, 'prep-1', scanLine) })
  act(() => result.current.cancel())
  expect(result.current.active).toBeNull()
  expect(applyEdit).not.toHaveBeenCalled()
  expect(commitScanEdit).not.toHaveBeenCalled()
})

test('reconstructs a patterned line before opening its edit preview', async () => {
  const { result } = renderHook(() => useTextEditing({
    doc, applyEdit: (edit) => edit(), report: vi.fn(), scanPreparationId: 'prep-1',
  }))
  vi.mocked(reconstructScanEdit).mockResolvedValue(Uint8Array.of(137, 80, 78, 71).buffer)
  await act(async () => {
    await result.current.openScan(0, 'prep-1', { ...scanLine, paper: null, reconstructBackground: true })
  })
  expect(reconstructScanEdit).toHaveBeenCalledWith('prep-1', scanLine.id)
  expect(result.current.active?.scan?.backgroundUrl).toBe('data:image/png;base64,iVBORw==')
  expect(commitScanEdit).not.toHaveBeenCalled()
})
