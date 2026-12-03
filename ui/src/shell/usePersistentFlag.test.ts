import { act, cleanup, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { usePersistentFlag } from './usePersistentFlag'

beforeEach(() => localStorage.clear())
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

test('the flag persists across mounts', () => {
  const first = renderHook(() => usePersistentFlag('test', false))
  expect(first.result.current[0]).toBe(false)
  act(() => first.result.current[1]((value) => !value))
  first.unmount()
  const second = renderHook(() => usePersistentFlag('test', false))
  expect(second.result.current[0]).toBe(true)
  act(() => second.result.current[1](false))
  expect(localStorage.getItem('test')).toBe('0')
})

test('the flag works in memory if storage throws', () => {
  for (const method of ['getItem', 'setItem'] as const) {
    vi.spyOn(Storage.prototype, method).mockImplementation(() => { throw new Error('Storage disabled') })
  }
  const { result } = renderHook(() => usePersistentFlag('test', true))
  expect(result.current[0]).toBe(true)
  act(() => result.current[1](false))
  expect(result.current[0]).toBe(false)
})
