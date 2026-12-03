import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, test, vi } from 'vitest'
import { retryScanLine } from '../api/ipc'
import ScanRecognitionRetry from './ScanRecognitionRetry'

vi.mock('../api/ipc', () => ({ retryScanLine: vi.fn() }))

test('previews a crop and changes the draft only after the user picks a reading', async () => {
  const onPick = vi.fn()
  vi.mocked(retryScanLine).mockResolvedValue({
    preview: [137, 80, 78, 71],
    readings: [{ method: 'Adjusted contrast', text: '01.12.2024' }],
  })
  render(<ScanRecognitionRetry preparationId="7" lineId={3} onPick={onPick} disabled={false} />)
  const user = userEvent.setup()
  await user.click(screen.getByRole('button', { name: 'Retry Recognition' }))
  expect(retryScanLine).toHaveBeenCalledWith('7', 3)
  expect(await screen.findByRole('img', { name: 'Original scanned line' })).toBeInTheDocument()
  expect(onPick).not.toHaveBeenCalled()
  await user.click(screen.getByRole('button', { name: 'Adjusted contrast 01.12.2024' }))
  expect(onPick).toHaveBeenCalledWith('01.12.2024')
})
