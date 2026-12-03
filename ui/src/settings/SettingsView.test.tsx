import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import { installScanModel, removeScanModel, scanModelEnabled, scanModelInstalled, setScanModelEnabled } from '../api/ipc'
import SettingsView from './SettingsView'

vi.mock('../api/ipc', () => ({
  scanModelInstalled: vi.fn(),
  scanModelEnabled: vi.fn(),
  setScanModelEnabled: vi.fn(),
  installScanModel: vi.fn(),
  removeScanModel: vi.fn(),
}))

afterEach(() => { cleanup(); vi.resetAllMocks() })

test('offers the optional download and can remove the installed model', async () => {
  vi.mocked(scanModelInstalled).mockResolvedValue(false)
  vi.mocked(scanModelEnabled).mockResolvedValue(true)
  vi.mocked(installScanModel).mockResolvedValue()
  vi.mocked(removeScanModel).mockResolvedValue()
  const user = userEvent.setup()
  render(<SettingsView />)

  const install = await screen.findByRole('button', { name: 'Install Model' })
  expect(installScanModel).not.toHaveBeenCalled()
  await user.click(install)
  const remove = await screen.findByRole('button', { name: 'Remove Model' })
  expect(installScanModel).toHaveBeenCalledTimes(1)
  await user.click(remove)
  expect(await screen.findByRole('button', { name: 'Install Model' })).toBeEnabled()
  expect(removeScanModel).toHaveBeenCalledTimes(1)
})

test('shows download progress and lets the user disable reconstruction', async () => {
  vi.mocked(scanModelInstalled).mockResolvedValue(false)
  vi.mocked(scanModelEnabled).mockResolvedValueOnce(false).mockResolvedValueOnce(true)
  let finish!: () => void
  vi.mocked(installScanModel).mockImplementationOnce((onProgress) => {
    onProgress({ stage: 'downloading', received: 25, total: 100 })
    return new Promise<void>((resolve) => { finish = resolve })
  })
  vi.mocked(setScanModelEnabled).mockResolvedValue()
  const user = userEvent.setup()
  render(<SettingsView />)
  await user.click(await screen.findByRole('button', { name: 'Install Model' }))
  expect(screen.getByRole('progressbar')).toHaveAttribute('value', '25')
  finish()
  await screen.findByRole('button', { name: 'Remove Model' })
  const toggle = screen.getByRole('switch', { name: 'Use LaMa on uneven backgrounds' })
  await waitFor(() => expect(toggle).toBeChecked())
  await user.click(toggle)
  expect(setScanModelEnabled).toHaveBeenCalledWith(false)
  expect(toggle).not.toBeChecked()
})
