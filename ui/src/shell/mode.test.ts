import { act, renderHook } from '@testing-library/react'
import { expect, test } from 'vitest'
import { useEditorMode } from './mode'

test('a window starts in viewing mode and can switch to editing and back', () => {
  const { result } = renderHook(() => useEditorMode())
  expect(result.current[0]).toBe('viewing')
  act(() => result.current[1]('editing'))
  expect(result.current[0]).toBe('editing')
  act(() => result.current[1]('viewing'))
  expect(result.current[0]).toBe('viewing')
})
