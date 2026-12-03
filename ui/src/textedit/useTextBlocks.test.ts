import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { getTextBlocks } from '../api/ipc'
import type { DocInfo, TextBlock } from '../api/types'
import { useTextBlocks } from './useTextBlocks'

vi.mock('../api/ipc', () => ({ getTextBlocks: vi.fn() }))
afterEach(cleanup)

test('a previous revision resolving late cannot replace the current page overlays', async () => {
  const doc: DocInfo = {
    id: 1, path: 'document.pdf', title: 'document.pdf', encrypted: false, revision: 0, dirty: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  const first: TextBlock = {
    id: 0, page: 0, revision: 0, rect: { x: 5, y: 8, w: 30, h: 10 },
    confidence: 1, editable: true, reasons: [], content: { paragraphs: [] }, lineHeightPt: 12,
  }
  const second = { ...first, revision: 1, rect: { ...first.rect, x: 100 } }
  let resolveFirst: (blocks: TextBlock[]) => void = () => {}
  vi.mocked(getTextBlocks)
    .mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve }))
    .mockResolvedValueOnce([second])
  const onError = vi.fn()
  const { result, rerender } = renderHook(
    ({ revision }) => useTextBlocks({ ...doc, revision }, 0, true, onError),
    { initialProps: { revision: 0 } },
  )
  rerender({ revision: 1 })
  await waitFor(() => expect(result.current.get(0)).toEqual([second]))
  await act(async () => { resolveFirst([first]) })
  expect(result.current.get(0)).toEqual([second])
  expect(onError).not.toHaveBeenCalled()
})
