import { renderHook } from '@testing-library/react'
import { expect, test } from 'vitest'
import { SHELL_TABS, useShellTab } from './tabs'

test('the tabs are File, Edit, Pages, Compress and Settings, in that order', () => {
  expect(SHELL_TABS.map((tab) => [tab.id, tab.label])).toEqual([
    ['file', 'File'], ['edit', 'Edit'], ['pages', 'Pages'], ['compress', 'Compress'], ['settings', 'Settings'],
  ])
})

test('a window opens on the File tab', () => {
  const { result } = renderHook(() => useShellTab())
  expect(result.current[0]).toBe('file')
})
