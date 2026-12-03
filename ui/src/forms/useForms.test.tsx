import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { DocInfo } from '../api/types'
import { useForms } from './useForms'
import { getFormInfo } from '../api/ipc'

vi.mock('../api/ipc', () => ({ getFormInfo: vi.fn(), listFormFields: vi.fn(), setFieldValue: vi.fn() }))

const doc = { id: 1, revision: 0, pages: [{ widthPt: 612, heightPt: 792 }] } as unknown as DocInfo
const apply = vi.fn()

beforeEach(() => vi.mocked(getFormInfo).mockResolvedValue({ fields: 3, widgets: 3, xfa: false, hasSignatureFields: false }))
afterEach(() => { cleanup(); vi.clearAllMocks() })

test('the form info loads for the document and the revision', async () => {
  const { result, rerender } = renderHook(({ d }) => useForms(d, true, apply), { initialProps: { d: doc } })
  await waitFor(() => expect(result.current.info?.fields).toBe(3))
  expect(getFormInfo).toHaveBeenCalledWith(1)
  rerender({ d: { ...doc, revision: 1 } })
  await waitFor(() => expect(getFormInfo).toHaveBeenCalledTimes(2))
})

test('filling and highlighting toggle, and leaving the editor stops filling', async () => {
  const { result, rerender } = renderHook(({ enabled }) => useForms(doc, enabled, apply), { initialProps: { enabled: true } })
  await waitFor(() => expect(result.current.info?.fields).toBe(3))
  expect(result.current.filling).toBe(false)
  act(() => result.current.setFilling(true))
  expect(result.current.filling).toBe(true)
  expect(result.current.render(0, 1)).not.toBeNull()
  act(() => result.current.setHighlight(true))
  expect(result.current.highlight).toBe(true)
  rerender({ enabled: false })
  expect(result.current.filling).toBe(false)
})

test('without a form nothing is rendered', async () => {
  vi.mocked(getFormInfo).mockResolvedValue({ fields: 0, widgets: 0, xfa: false, hasSignatureFields: false })
  const { result } = renderHook(() => useForms(doc, true, apply))
  await waitFor(() => expect(getFormInfo).toHaveBeenCalled())
  act(() => result.current.setFilling(true))
  expect(result.current.render(0, 1)).toBeNull()
})
