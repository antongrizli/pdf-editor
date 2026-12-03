import { cleanup, renderHook, waitFor } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { listFontFamilies } from '../api/ipc'
import { useFontFamilies } from './useFontFamilies'

vi.mock('../api/ipc', () => ({ listFontFamilies: vi.fn() }))

afterEach(cleanup)

test('font families are requested once and failure retains the bundled choices', async () => {
  vi.mocked(listFontFamilies).mockRejectedValue(new Error('font service unavailable'))
  const first = renderHook(useFontFamilies)
  const second = renderHook(useFontFamilies)
  await waitFor(() => expect(listFontFamilies).toHaveBeenCalledOnce())
  expect(first.result.current).toEqual(['Noto Sans', 'Noto Sans Mono', 'Noto Serif'])
  expect(second.result.current).toBe(first.result.current)
})
