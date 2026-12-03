import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import FormatPanel from './FormatPanel'

afterEach(cleanup)

const frame = { x: 100, y: 200, w: 250.25, h: 60 }

test('shows the area position and size in points with one decimal', () => {
  render(<FormatPanel frame={frame} onFrame={vi.fn()} collapsed={false} onToggle={vi.fn()} />)
  expect(screen.getByLabelText('X')).toHaveValue('100.0')
  expect(screen.getByLabelText('Y')).toHaveValue('200.0')
  expect(screen.getByLabelText('Width')).toHaveValue('250.3')
  expect(screen.getByLabelText('Height')).toHaveValue('60.0')
})

test('a valid entry reports the new frame', () => {
  const onFrame = vi.fn()
  render(<FormatPanel frame={frame} onFrame={onFrame} collapsed={false} onToggle={vi.fn()} />)
  fireEvent.change(screen.getByLabelText('Width'), { target: { value: '300' } })
  expect(onFrame).toHaveBeenLastCalledWith({ ...frame, w: 300 })
})

test('an invalid or empty entry is flagged and does not change the frame', () => {
  const onFrame = vi.fn()
  render(<FormatPanel frame={frame} onFrame={onFrame} collapsed={false} onToggle={vi.fn()} />)
  const width = screen.getByLabelText('Width')
  fireEvent.change(width, { target: { value: 'abc' } })
  expect(width).toHaveAttribute('aria-invalid', 'true')
  fireEvent.change(width, { target: { value: '' } })
  expect(width).toHaveAttribute('aria-invalid', 'true')
  expect(onFrame).not.toHaveBeenCalled()
  fireEvent.change(width, { target: { value: '120' } })
  expect(width).not.toHaveAttribute('aria-invalid', 'true')
  expect(onFrame).toHaveBeenCalledWith({ ...frame, w: 120 })
})

test('all fields are disabled when no text area is active', () => {
  render(<FormatPanel frame={null} onFrame={vi.fn()} collapsed={false} onToggle={vi.fn()} />)
  for (const name of ['X', 'Y', 'Width', 'Height']) expect(screen.getByLabelText(name)).toBeDisabled()
})

test('collapsed hides the fields and the toggle reopens the panel', () => {
  const onToggle = vi.fn()
  render(<FormatPanel frame={frame} onFrame={vi.fn()} collapsed onToggle={onToggle} />)
  expect(screen.queryByLabelText('Width')).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Show format panel' }))
  expect(onToggle).toHaveBeenCalledTimes(1)
})
