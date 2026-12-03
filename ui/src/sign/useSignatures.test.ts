import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { deleteSignature, listSignatures, saveSignature } from '../api/ipc'
import type { Signature } from '../api/types'
import { useSignatures } from './useSignatures'

vi.mock('../api/ipc', () => ({
  listSignatures: vi.fn(),
  saveSignature: vi.fn(),
  deleteSignature: vi.fn(),
}))

afterEach(() => {
  cleanup()
  vi.resetAllMocks()
})

const sig = (id: string, name = id): Signature => ({ id, name, kind: 'drawn', png: [1, 2], widthPx: 20, heightPx: 10 })
const open = (onError?: (e: unknown) => void) => renderHook(() => useSignatures({ onError }))

test('loads the library on mount and exposes warnings', async () => {
  vi.mocked(listSignatures).mockResolvedValue({ signatures: [sig('a')], warnings: ['entry 2 skipped'] })
  const { result } = open()
  expect(result.current.loading).toBe(true)
  await waitFor(() => expect(result.current.loading).toBe(false))
  expect(result.current.signatures.map((s) => s.id)).toEqual(['a'])
  expect(result.current.warnings).toEqual(['entry 2 skipped'])
  expect(result.current.error).toBeNull()
})

test('save appends the stored signature and returns it', async () => {
  vi.mocked(listSignatures).mockResolvedValue({ signatures: [sig('a')], warnings: [] })
  vi.mocked(saveSignature).mockResolvedValue(sig('b', 'Work'))
  const { result } = open()
  await waitFor(() => expect(result.current.loading).toBe(false))
  let saved: Signature | null = null
  await act(async () => { saved = await result.current.save('Work', 'typed', new Uint8Array([9])) })
  expect(saveSignature).toHaveBeenCalledWith('Work', 'typed', new Uint8Array([9]))
  expect(saved).toEqual(sig('b', 'Work'))
  expect(result.current.signatures.map((s) => s.id)).toEqual(['a', 'b'])
})

test('delete removes the signature once the app confirms', async () => {
  vi.mocked(listSignatures).mockResolvedValue({ signatures: [sig('a'), sig('b')], warnings: [] })
  vi.mocked(deleteSignature).mockResolvedValue()
  const { result } = open()
  await waitFor(() => expect(result.current.loading).toBe(false))
  await act(async () => { await result.current.remove('a') })
  expect(deleteSignature).toHaveBeenCalledWith('a')
  expect(result.current.signatures.map((s) => s.id)).toEqual(['b'])
})

test('a failed save keeps the list, records the error, reports it and returns null', async () => {
  const err = { kind: 'InvalidRequest', message: 'the image is larger than 25 MB' }
  vi.mocked(listSignatures).mockResolvedValue({ signatures: [sig('a')], warnings: [] })
  vi.mocked(saveSignature).mockRejectedValue(err)
  const onError = vi.fn()
  const { result } = open(onError)
  await waitFor(() => expect(result.current.loading).toBe(false))
  let saved: Signature | null = sig('x')
  await act(async () => { saved = await result.current.save('Big', 'image', new Uint8Array(1)) })
  expect(saved).toBeNull()
  expect(result.current.error).toEqual(err)
  expect(onError).toHaveBeenCalledWith(err)
  expect(result.current.signatures.map((s) => s.id)).toEqual(['a'])
})

test('a failed delete keeps the signature; a failed load ends loading with the error', async () => {
  vi.mocked(listSignatures).mockResolvedValueOnce({ signatures: [sig('a')], warnings: [] })
  vi.mocked(deleteSignature).mockRejectedValue({ kind: 'Io', message: 'disk' })
  const { result } = open()
  await waitFor(() => expect(result.current.loading).toBe(false))
  await act(async () => { await result.current.remove('a') })
  expect(result.current.signatures).toHaveLength(1)
  expect(result.current.error).toEqual({ kind: 'Io', message: 'disk' })

  cleanup()
  vi.mocked(listSignatures).mockRejectedValue({ kind: 'Io', message: 'nope' })
  const failed = open()
  await waitFor(() => expect(failed.result.current.loading).toBe(false))
  expect(failed.result.current.signatures).toEqual([])
  expect(failed.result.current.error).toEqual({ kind: 'Io', message: 'nope' })
})

test('a later successful action clears the previous error', async () => {
  vi.mocked(listSignatures).mockResolvedValue({ signatures: [], warnings: [] })
  vi.mocked(saveSignature).mockRejectedValueOnce({ kind: 'Io', message: 'x' }).mockResolvedValueOnce(sig('a'))
  const { result } = open()
  await waitFor(() => expect(result.current.loading).toBe(false))
  await act(async () => { await result.current.save('n', 'drawn', []) })
  expect(result.current.error).not.toBeNull()
  await act(async () => { await result.current.save('n', 'drawn', []) })
  expect(result.current.error).toBeNull()
})

test('a list result that arrives after a save or remove is merged, not allowed to overwrite', async () => {
  let resolveList!: (v: { signatures: Signature[]; warnings: string[] }) => void
  vi.mocked(listSignatures).mockReturnValue(new Promise((r) => { resolveList = r }))
  vi.mocked(saveSignature).mockResolvedValue(sig('b'))
  vi.mocked(deleteSignature).mockResolvedValue()
  const { result } = open()
  await act(async () => { await result.current.save('B', 'drawn', []) })
  await act(async () => { await result.current.remove('c') })
  await act(async () => { resolveList({ signatures: [sig('a'), sig('c')], warnings: [] }) })
  expect(result.current.signatures.map((s) => s.id)).toEqual(['a', 'b'])
  expect(result.current.loading).toBe(false)
})

test('callbacks keep their identity and use the latest onError', async () => {
  vi.mocked(listSignatures).mockResolvedValue({ signatures: [], warnings: [] })
  vi.mocked(saveSignature).mockRejectedValue({ kind: 'Io', message: 'x' })
  const first = vi.fn()
  const second = vi.fn()
  const { result, rerender } = renderHook(({ cb }) => useSignatures({ onError: cb }), { initialProps: { cb: first } })
  await waitFor(() => expect(result.current.loading).toBe(false))
  const save = result.current.save
  rerender({ cb: second })
  expect(result.current.save).toBe(save)
  await act(async () => { await result.current.save('n', 'drawn', []) })
  expect(second).toHaveBeenCalledTimes(1)
  expect(first).not.toHaveBeenCalled()
})
