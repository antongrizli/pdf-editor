import { act, cleanup, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cancelCompress, closeCompressPreview, compressPreview } from '../api/ipc'
import type { CompressPreview } from '../api/types'
import { preview, source } from './fixtures.test-helper'
import { useCompress } from './useCompress'

vi.mock('../api/ipc', () => ({
  cancelCompress: vi.fn(),
  closeCompressPreview: vi.fn(),
  compressPreview: vi.fn(),
}))

beforeEach(() => {
  vi.useFakeTimers()
  vi.mocked(cancelCompress).mockResolvedValue()
  vi.mocked(closeCompressPreview).mockResolvedValue()
  vi.mocked(compressPreview).mockResolvedValue(preview)
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.resetAllMocks()
  vi.useRealTimers()
})

const advance = (ms = 500) => act(() => vi.advanceTimersByTimeAsync(ms))
const open = () => renderHook(useCompress, { initialProps: { doc: source, active: true } })

test('debounces and runs once per settled value', async () => {
  const { result } = open()
  act(() => result.current.setPercent(40))
  await advance(100)
  act(() => result.current.setPercent(41))
  await advance(100)
  act(() => result.current.setPercent(42))
  await advance(499)
  expect(compressPreview).not.toHaveBeenCalled()
  await advance(1)
  expect(compressPreview).toHaveBeenCalledExactlyOnceWith(1, { kind: 'percent', value: 42 }, expect.any(Function))
  expect(vi.mocked(cancelCompress).mock.invocationCallOrder[0])
    .toBeLessThan(vi.mocked(compressPreview).mock.invocationCallOrder[0])
})

test('max size uses the binary MB', async () => {
  const { result } = open()
  act(() => {
    result.current.setMode('maxSize')
    result.current.setMb(10)
  })
  await advance()
  expect(compressPreview).toHaveBeenCalledExactlyOnceWith(1, { kind: 'maxBytes', value: 10485760 }, expect.any(Function))
})

test('out-of-range values do not run', async () => {
  const { result } = open()
  for (const percent of [0, 96, NaN, 30.5]) {
    act(() => result.current.setPercent(percent))
    await advance()
  }
  act(() => {
    result.current.setMb(0.05)
    result.current.setMode('maxSize')
  })
  await advance()
  act(() => result.current.setMb(5000))
  await advance()
  expect(compressPreview).not.toHaveBeenCalled()
})

test('revision change makes the current preview stale and recomputes', async () => {
  const { rerender, result } = open()
  await advance()
  expect(result.current.result).toEqual(preview)
  const nextPreview = { ...preview, sourceRevision: 2 }
  vi.mocked(compressPreview).mockResolvedValueOnce(nextPreview)
  rerender({ doc: { ...source, revision: 2 }, active: true })
  expect(result.current.stale).toBe(true)
  expect(result.current.result).toBeNull()
  await advance()
  expect(compressPreview).toHaveBeenCalledTimes(2)
  expect(result.current.result).toEqual(nextPreview)
  expect(result.current.stale).toBe(false)
})

test('a response for a different revision reschedules the run', async () => {
  const { result } = open()
  vi.mocked(compressPreview).mockResolvedValueOnce({ ...preview, sourceRevision: 2 })
  await advance()
  expect(result.current.stale).toBe(true)
  expect(result.current.result).toBeNull()
  await advance()
  expect(result.current.result).toEqual(preview)
  expect(result.current.stale).toBe(false)
})

test('leaving the tab cancels and closes the preview', async () => {
  const { result, rerender } = open()
  await advance()
  vi.mocked(cancelCompress).mockClear()
  rerender({ doc: source, active: false })
  await advance(0)
  expect(cancelCompress).toHaveBeenCalledExactlyOnceWith(1)
  expect(closeCompressPreview).toHaveBeenCalledExactlyOnceWith(1)
  expect(result.current.result).toBeNull()
  rerender({ doc: source, active: true })
  expect(result.current.result).toBeNull()
})

test('a response that arrives after Cancel is ignored', async () => {
  let finish!: (value: CompressPreview) => void
  vi.mocked(compressPreview).mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
  const { result } = open()
  await advance()
  expect(result.current.running).toBe(true)
  act(() => result.current.cancel())
  await act(async () => finish(preview))
  expect(result.current.running).toBe(false)
  expect(result.current.result).toBeNull()
  await advance()
  expect(compressPreview).toHaveBeenCalledTimes(1)
})

test('cancelled runs are silent', async () => {
  vi.mocked(compressPreview).mockRejectedValueOnce({ kind: 'Cancelled' })
  const { result } = open()
  await advance()
  expect(result.current.error).toBeNull()
  expect(result.current.running).toBe(false)
})

test('a stale source reported by the core reschedules the run', async () => {
  const onError = vi.fn()
  const { result } = renderHook(() => useCompress({ doc: source, active: true, onError }))
  vi.mocked(compressPreview).mockRejectedValueOnce({ kind: 'Stale' })
  await advance()
  expect(result.current.stale).toBe(true)
  expect(result.current.result).toBeNull()
  expect(onError).not.toHaveBeenCalled()
  await advance()
  expect(result.current.result).toEqual(preview)
  expect(result.current.stale).toBe(false)
})

test('only a missed maximum-size preview can opt in to a smaller copy', async () => {
  const missed = { ...preview, targetMet: false }
  vi.mocked(compressPreview).mockResolvedValueOnce(missed).mockResolvedValueOnce(preview)
    .mockResolvedValueOnce(missed)
  const { result } = open()
  await advance()
  expect(result.current.canTrySmallerCopy).toBe(false)
  act(() => result.current.setMode('maxSize'))
  await advance()
  expect(result.current.canTrySmallerCopy).toBe(false)
  act(() => result.current.setMb(1))
  await advance()
  expect(result.current.canTrySmallerCopy).toBe(true)
  expect(compressPreview).toHaveBeenCalledTimes(3)

  act(() => result.current.trySmallerCopy())
  expect(result.current.result).toBeNull()
  await advance()
  expect(compressPreview).toHaveBeenLastCalledWith(1, { kind: 'maxBytes', value: 1048576 }, expect.any(Function), true)
  expect(result.current.smallerCopy).toBe(true)
  expect(result.current.canTrySmallerCopy).toBe(false)

  act(() => result.current.useNormalCompression())
  await advance()
  expect(compressPreview).toHaveBeenLastCalledWith(1, { kind: 'maxBytes', value: 1048576 }, expect.any(Function))
  expect(result.current.smallerCopy).toBe(false)
})

test.each(['target', 'document', 'source revision'] as const)('a change to the %s discards smaller-copy consent', async (change) => {
  vi.mocked(compressPreview).mockResolvedValue({ ...preview, targetMet: false })
  const { result, rerender } = open()
  act(() => result.current.setMode('maxSize'))
  await advance()
  act(() => result.current.trySmallerCopy())
  await advance()

  if (change === 'target') act(() => result.current.setMb(1))
  if (change === 'document') rerender({ doc: { ...source, id: 5 }, active: true })
  if (change === 'source revision') rerender({ doc: { ...source, revision: 2 }, active: true })

  expect(result.current.smallerCopy).toBe(false)
  expect(result.current.result).toBeNull()
  await advance()
  expect(compressPreview).toHaveBeenLastCalledWith(
    change === 'document' ? 5 : 1,
    { kind: 'maxBytes', value: change === 'target' ? 1048576 : 5242880 },
    expect.any(Function),
  )
})

test('a stale smaller copy retries with normal compression for the changed source', async () => {
  vi.mocked(compressPreview).mockResolvedValueOnce({ ...preview, targetMet: false })
    .mockRejectedValueOnce({ kind: 'Stale' })
  const { result } = open()
  act(() => result.current.setMode('maxSize'))
  await advance()
  act(() => result.current.trySmallerCopy())
  await advance()
  expect(result.current.stale).toBe(true)
  expect(result.current.smallerCopy).toBe(false)
  await advance()
  expect(compressPreview).toHaveBeenLastCalledWith(1, { kind: 'maxBytes', value: 5242880 }, expect.any(Function))
  expect(result.current.result).toEqual(preview)
})
