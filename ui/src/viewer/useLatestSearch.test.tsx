import { act, renderHook } from '@testing-library/react'
import { expect, test } from 'vitest'
import { useLatestSearch } from './useLatestSearch'

function deferred<T>() {
  let resolve!: (v: T) => void
  let reject!: (e: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

test('late result for an older query is discarded, latest applied', async () => {
  const { result } = renderHook(() => useLatestSearch<string>(1))
  const a = deferred<string>()
  const b = deferred<string>()
  const ra = result.current(a.promise)
  const rb = result.current(b.promise)
  await act(async () => {
    b.resolve('B')
    a.resolve('A')
  })
  expect(await ra).toBeNull()
  expect(await rb).toBe('B')
})

test('result arriving after the doc changed is discarded', async () => {
  const { result, rerender } = renderHook(({ id }) => useLatestSearch<string>(id), { initialProps: { id: 1 } })
  const a = deferred<string>()
  const ra = result.current(a.promise)
  rerender({ id: 2 })
  await act(async () => a.resolve('A'))
  expect(await ra).toBeNull()
})

test('late rejection from a superseded query is swallowed', async () => {
  const { result } = renderHook(() => useLatestSearch<string>(1))
  const a = deferred<string>()
  const ra = result.current(a.promise)
  void result.current(Promise.resolve('B'))
  await act(async () => a.reject(new Error('old')))
  expect(await ra).toBeNull()
})

test('late rejection after a doc change is swallowed', async () => {
  const { result, rerender } = renderHook(({ id }) => useLatestSearch<string>(id), { initialProps: { id: 1 } })
  const a = deferred<string>()
  const ra = result.current(a.promise)
  rerender({ id: 2 })
  await act(async () => a.reject({ kind: 'UnknownDoc', message: 1 }))
  expect(await ra).toBeNull()
})

test('rejection from the current query propagates', async () => {
  const { result } = renderHook(() => useLatestSearch<string>(1))
  const a = deferred<string>()
  const ra = result.current(a.promise)
  const assertion = expect(ra).rejects.toThrow('boom')
  await act(async () => a.reject(new Error('boom')))
  await assertion
})
