import { act, renderHook } from '@testing-library/react'
import { beforeEach, expect, test, vi } from 'vitest'
import { cancelSearchable, commitSearchable, prepareSearchable } from '../api/ipc'
import type { OcrPreparation, OcrProgress } from '../api/types'
import { useSearchable } from './useSearchable'

vi.mock('../api/ipc', () => ({
  cancelSearchable: vi.fn().mockResolvedValue(undefined),
  commitSearchable: vi.fn(),
  prepareSearchable: vi.fn(),
}))

const prepared = { preparationId: 'old', recognizedPages: 1, skippedPages: 0 }
const progress: OcrProgress = { stage: 'recognizing', completed: 0, total: 1, page: 0 }

beforeEach(() => vi.clearAllMocks())

test('cancels and ignores an old preparation and progress after a new run starts', async () => {
  let resolveOld!: (value: OcrPreparation) => void
  const old = new Promise<OcrPreparation>((resolve) => { resolveOld = resolve })
  const prepare = vi.mocked(prepareSearchable).mockReturnValueOnce(old).mockImplementationOnce(async () => ({
    preparationId: 'new', recognizedPages: 0, skippedPages: 1,
  }))
  const applyEdit = vi.fn()
  const { result } = renderHook(() => useSearchable({ docId: 1, revision: 3, sourceVersion: 0, applyEdit }))
  await act(async () => { void result.current.start([0], ['en-US']) })
  act(() => result.current.cancel())
  expect(result.current.status.kind).toBe('cancelled')
  expect(cancelSearchable).toHaveBeenCalledWith(1)
  await act(async () => { await result.current.start([1], ['en-US']) })
  expect(result.current.status.kind).toBe('empty')
  await act(async () => {
    prepare.mock.calls[0][4](progress)
    resolveOld(prepared)
    await old
  })
  expect(result.current.status.kind).toBe('empty')
  expect(commitSearchable).not.toHaveBeenCalled()
  expect(applyEdit).not.toHaveBeenCalled()
})

test.each([
  { docId: 2, revision: 3, sourceVersion: 0 },
  { docId: 1, revision: 4, sourceVersion: 0 },
  { docId: 1, revision: 3, sourceVersion: 1 },
])('discards a pending preparation after the source becomes %j', async (nextSource) => {
  let resolve!: (value: OcrPreparation) => void
  const job = new Promise<OcrPreparation>((done) => { resolve = done })
  const prepare = vi.mocked(prepareSearchable).mockReturnValueOnce(job)
  const applyEdit = vi.fn()
  const { result, rerender } = renderHook((source) => useSearchable({ ...source, applyEdit }), {
    initialProps: { docId: 1, revision: 3, sourceVersion: 0 },
  })
  await act(async () => { void result.current.start([0], ['en-US']) })
  rerender(nextSource)
  await act(async () => {
    prepare.mock.calls[0][4](progress)
    resolve(prepared)
    await job
  })
  expect(cancelSearchable).toHaveBeenCalledWith(1)
  expect(result.current.status.kind).toBe(nextSource.docId === 1 ? 'stale' : 'idle')
  expect(applyEdit).not.toHaveBeenCalled()
})
