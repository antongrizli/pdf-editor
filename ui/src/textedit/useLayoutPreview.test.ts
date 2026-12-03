import type { JSONContent } from '@tiptap/core'
import { act, cleanup, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { previewScanEdit, previewTextBox, previewTextLayout } from '../api/ipc'
import type { LayoutPreview, TextBlock } from '../api/types'
import { PREVIEW_DEBOUNCE_MS, useLayoutPreview } from './useLayoutPreview'

vi.mock('../api/ipc', () => ({ previewScanEdit: vi.fn(), previewTextLayout: vi.fn(), previewTextBox: vi.fn() }))
const requestPreview = vi.mocked(previewTextLayout)
const block: TextBlock = {
  id: 3, page: 2, revision: 7, rect: { x: 5, y: 8, w: 30, h: 10 },
  confidence: 1, editable: true, reasons: [], content: { paragraphs: [] }, lineHeightPt: 12,
}
const preview: LayoutPreview = { rect: block.rect, overlaps: [], exceedsPage: false, overflowsFrame: false, notices: [] }
const draft = (text: string): JSONContent => ({ type: 'doc', content: [{ type: 'text', text }] })

function deferred() {
  let resolve!: (value: LayoutPreview) => void
  const promise = new Promise<LayoutPreview>((done) => { resolve = done })
  return { promise, resolve }
}

async function advance(ms: number) {
  await act(async () => { await vi.advanceTimersByTimeAsync(ms) })
}

beforeEach(() => { vi.useFakeTimers() })
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  requestPreview.mockReset()
})

test('debounces three edits and sends the latest draft with the selected block revision', async () => {
  const latest = draft('Third')
  requestPreview.mockResolvedValueOnce(preview)
  const { result, rerender } = renderHook(({ content }) => useLayoutPreview({ page: 2, block }, content, 1), {
    initialProps: { content: draft('First') },
  })
  await advance(50)
  rerender({ content: draft('Second') })
  await advance(50)
  rerender({ content: latest })
  await advance(PREVIEW_DEBOUNCE_MS - 1)
  expect(requestPreview).not.toHaveBeenCalled()
  await advance(1)
  expect(requestPreview).toHaveBeenCalledExactlyOnceWith(1, 2, 3, 7, latest)
  expect(result.current).toBe(preview)
})

test('discards an older response even while the next request is still debouncing', async () => {
  const older = deferred()
  requestPreview.mockReturnValueOnce(older.promise).mockResolvedValueOnce(preview)
  const { result, rerender } = renderHook(({ content }) => useLayoutPreview({ page: 2, block }, content, 1), {
    initialProps: { content: draft('Old') },
  })
  await advance(PREVIEW_DEBOUNCE_MS)
  expect(requestPreview).toHaveBeenCalledTimes(1)
  rerender({ content: draft('New') })
  await act(async () => { older.resolve({ ...preview, exceedsPage: true }) })
  expect(result.current).toBeNull()
  expect(requestPreview).toHaveBeenCalledTimes(1)
  await advance(PREVIEW_DEBOUNCE_MS)
  expect(result.current).toBe(preview)
})

test('clears the previous result immediately when the document or the selection changes', async () => {
  const content = draft('New')
  const next = deferred()
  requestPreview.mockResolvedValueOnce(preview).mockReturnValueOnce(next.promise)
  const { result, rerender } = renderHook(
    ({ active, docId }) => useLayoutPreview(active, content, docId),
    { initialProps: { active: { page: 2, block } as { page: number; block: TextBlock } | null, docId: 1 } },
  )
  await advance(PREVIEW_DEBOUNCE_MS)
  expect(result.current).toBe(preview)
  rerender({ active: { page: 2, block }, docId: 2 })
  expect(result.current).toBeNull()
  await advance(PREVIEW_DEBOUNCE_MS)
  rerender({ active: null, docId: 2 })
  await act(async () => { next.resolve(preview) })
  expect(result.current).toBeNull()
})


test('a box draft previews through preview_text_box', async () => {
  vi.mocked(previewTextBox).mockResolvedValue(preview)
  const content = draft('Hello')
  const box = { x: 72, y: 72, w: 240, h: 30 }
  const { result } = renderHook(() => useLayoutPreview({ page: 2, block, box }, content, 1))
  await advance(PREVIEW_DEBOUNCE_MS)
  expect(previewTextBox).toHaveBeenCalledWith(1, 2, block.revision, box, content)
  expect(requestPreview).not.toHaveBeenCalled()
  expect(result.current).toBe(preview)
})

test('a frame is sent with the preview request immediately, without the typing debounce', async () => {
  requestPreview.mockResolvedValue(preview)
  const frame = { x: 10, y: 20, w: 100, h: 30 }
  const content = draft('Hi')
  const { result } = renderHook(() => useLayoutPreview({ page: 2, block }, content, 1, frame))
  await advance(0)
  expect(requestPreview).toHaveBeenCalledExactlyOnceWith(1, 2, 3, 7, content, frame)
  expect(result.current).toBe(preview)
})

test('a drawn box previews at the frame instead of the original box', async () => {
  vi.mocked(previewTextBox).mockResolvedValue(preview)
  const content = draft('Hi')
  const frame = { x: 80, y: 90, w: 150, h: 30 }
  renderHook(() => useLayoutPreview({ page: 2, block, box: { x: 72, y: 72, w: 240, h: 30 } }, content, 1, frame))
  await advance(0)
  expect(previewTextBox).toHaveBeenCalledWith(1, 2, block.revision, frame, content)
})

test('while a frame preview is in flight only the latest frame is queued', async () => {
  const first = deferred()
  requestPreview.mockReturnValueOnce(first.promise).mockResolvedValue(preview)
  const content = draft('Hi')
  const frames = [1, 2, 3, 4].map((n) => ({ x: n, y: 0, w: 100, h: 30 }))
  const { rerender, result } = renderHook(({ frame }) => useLayoutPreview({ page: 2, block }, content, 1, frame), {
    initialProps: { frame: frames[0] },
  })
  await advance(0)
  rerender({ frame: frames[1] })
  rerender({ frame: frames[2] })
  rerender({ frame: frames[3] })
  await advance(0)
  expect(requestPreview).toHaveBeenCalledTimes(1)
  first.resolve(preview)
  await advance(0)
  expect(requestPreview).toHaveBeenCalledTimes(2)
  expect(requestPreview).toHaveBeenLastCalledWith(1, 2, 3, 7, content, frames[3])
  expect(result.current).toBe(preview)
})

test('a scan draft previews with its preparation and replacement frame', async () => {
  vi.mocked(previewScanEdit).mockResolvedValueOnce(preview)
  const content = draft('Corrected line')
  const frame = { x: 80, y: 90, w: 150, h: 30 }
  const active = { page: 2, block, box: block.rect, scan: { preparationId: 'prep-2' } }
  const { result } = renderHook(() => useLayoutPreview(active, content, 1, frame))
  await advance(0)
  expect(previewScanEdit).toHaveBeenCalledExactlyOnceWith('prep-2', block.id, content, frame)
  expect(result.current).toBe(preview)
})
