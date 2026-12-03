import { invoke } from '@tauri-apps/api/core'
import { beforeEach, expect, test, vi } from 'vitest'
import { focusWindowWith, openWindow, quitCancelled, takeStartupPath } from './ipc'
import { resetStartupForTests, takeStartupPathOnce } from './startup'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

beforeEach(() => {
  vi.resetAllMocks()
  resetStartupForTests()
})

test('the startup path is requested once per page load', async () => {
  vi.mocked(invoke).mockResolvedValue('/d/a.pdf')
  expect(await takeStartupPathOnce()).toBe('/d/a.pdf')
  expect(await takeStartupPathOnce()).toBe('/d/a.pdf')
  expect(invoke).toHaveBeenCalledTimes(1)
  expect(invoke).toHaveBeenCalledWith('take_startup_path')
})

test('window commands send the documented arguments', async () => {
  vi.mocked(invoke).mockResolvedValue(null)
  await openWindow()
  expect(invoke).toHaveBeenLastCalledWith('open_window', { path: null })
  await openWindow('/d/b.pdf')
  expect(invoke).toHaveBeenLastCalledWith('open_window', { path: '/d/b.pdf' })
  await takeStartupPath()
  expect(invoke).toHaveBeenLastCalledWith('take_startup_path')
  await focusWindowWith('/d/c.pdf')
  expect(invoke).toHaveBeenLastCalledWith('focus_window_with', { path: '/d/c.pdf' })
  await quitCancelled()
  expect(invoke).toHaveBeenLastCalledWith('quit_cancelled')
})
