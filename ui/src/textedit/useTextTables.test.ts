import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { getTextTables } from '../api/ipc'
import type { DocInfo, TextTable } from '../api/types'
import { useTextTables } from './useTextTables'

vi.mock('../api/ipc', () => ({ getTextTables: vi.fn() }))
afterEach(() => { cleanup(); vi.mocked(getTextTables).mockReset() })

const page = { index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }
const doc: DocInfo = {
  id: 1, path: 'document.pdf', title: 'document.pdf', encrypted: false, revision: 0, dirty: false,
  canUndo: false, canRedo: false, pages: [page, { ...page, index: 1 }, { ...page, index: 2 }, { ...page, index: 3 }],
}
const table = (revision: number, pageIndex: number, x = 10): TextTable => ({
  id: 0, page: pageIndex, revision, rect: { x, y: 10, w: 100, h: 40 }, rows: 2, cols: 2,
  cells: [{ row: 0, col: 0, block: 1, rect: { x, y: 10, w: 50, h: 12 } }],
})

test('fetches the current and neighbouring pages once enabled, keyed by page', async () => {
  vi.mocked(getTextTables).mockImplementation(async (_doc, index) => [table(0, index)])
  const { result } = renderHook(() => useTextTables(doc, 1, true))
  await waitFor(() => expect([...result.current.keys()].sort()).toEqual([0, 1, 2]))
  expect(getTextTables).toHaveBeenCalledTimes(3)
  expect(result.current.get(1)?.[0].page).toBe(1)
})

test('does nothing while disabled', () => {
  const { result } = renderHook(() => useTextTables(doc, 0, false))
  expect(getTextTables).not.toHaveBeenCalled()
  expect(result.current.size).toBe(0)
})

test('a failing request is ignored: tables only decorate the page', async () => {
  vi.mocked(getTextTables).mockRejectedValue(new Error('boom'))
  const { result } = renderHook(() => useTextTables(doc, 0, true))
  await act(async () => { await Promise.resolve() })
  expect(result.current.size).toBe(0)
})

test('a previous revision resolving late cannot replace the current tables', async () => {
  let resolveFirst: (tables: TextTable[]) => void = () => {}
  vi.mocked(getTextTables)
    .mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve }))
    .mockResolvedValue([table(1, 0, 99)])
  const { result, rerender } = renderHook(({ revision }) => useTextTables({ ...doc, revision }, 0, true), {
    initialProps: { revision: 0 },
  })
  rerender({ revision: 1 })
  await waitFor(() => expect(result.current.get(0)?.[0].rect.x).toBe(99))
  await act(async () => { resolveFirst([table(0, 0, 5)]) })
  expect(result.current.get(0)?.[0].rect.x).toBe(99)
})
