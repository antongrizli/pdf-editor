import { act, renderHook } from '@testing-library/react'
import { beforeEach, expect, test, vi } from 'vitest'
import { cancelSearchable, prepareScanEdit } from '../api/ipc'
import type { ScanEditPreparation } from '../api/types'
import { useScanEditing } from './useScanEditing'

vi.mock('../api/ipc', () => ({
  cancelSearchable: vi.fn().mockResolvedValue(undefined),
  prepareScanEdit: vi.fn(),
}))

const source = { doc: 4, revision: 2, page: 0, sourceVersion: 0 }
const prepared: ScanEditPreparation = { preparationId: 'scan-1', lines: [] }

beforeEach(() => vi.clearAllMocks())

test.each([
  { ...source, page: 1 },
  { ...source, sourceVersion: 1 },
  { ...source, revision: 3 },
  undefined,
])('drops old recognition and progress after a source change to %j', async (next) => {
  let finish!: (value: ScanEditPreparation) => void
  const old = new Promise<ScanEditPreparation>((resolve) => { finish = resolve })
  vi.mocked(prepareScanEdit).mockReturnValueOnce(old)
  const { result, rerender } = renderHook(({ source }) => useScanEditing(source), {
    initialProps: { source } as { source: typeof source | undefined },
  })
  await act(async () => { void result.current.start(['en-US']) })
  expect(prepareScanEdit).toHaveBeenCalledWith(4, 2, 0, ['en-US'], expect.any(Function))
  rerender({ source: next })
  await act(async () => {
    vi.mocked(prepareScanEdit).mock.calls[0][4]({ stage: 'prepared', completed: 1, total: 1 })
    finish(prepared)
    await old
  })
  expect(cancelSearchable).toHaveBeenCalledWith(4)
  expect(result.current.prepared).toBeUndefined()
  expect(result.current.status.kind).toBe('idle')
})

test('retains the preparation if its last progress message arrives after the response', async () => {
  const rect = { x: 10, y: 30, w: 88, h: 14 }
  const value = { ...prepared, lines: [{ id: 1, text: 'One', rect, frame: rect, paper: null, sizePt: 10, reason: 'Read-only' }] }
  vi.mocked(prepareScanEdit).mockResolvedValueOnce(value)
  const { result, unmount } = renderHook(() => useScanEditing(source))
  await act(async () => { await result.current.start(['en-US']) })
  act(() => vi.mocked(prepareScanEdit).mock.calls[0][4]({ stage: 'prepared', completed: 1, total: 1 }))
  expect(result.current.prepared).toBe(value)
  unmount()
  expect(cancelSearchable).toHaveBeenCalledWith(source.doc)
})
