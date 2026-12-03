import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { SearchablePanel } from './SearchablePanel'

const defaults = {
  pages: [0, 2],
  currentPage: 0,
  status: { kind: 'idle' } as const,
  onClose: vi.fn(),
  onCancel: vi.fn(),
}

beforeEach(() => localStorage.clear())
afterEach(cleanup)

test('offers current or all eligible pages without asking for languages', () => {
  localStorage.setItem('pdf-editor.ocr.languages', JSON.stringify(['unsupported', 'ru-RU', 'en-US']))
  const onStart = vi.fn()
  const panel = render(<SearchablePanel {...defaults} onStart={onStart} />)
  expect(onStart).not.toHaveBeenCalled()
  expect(screen.queryByRole('combobox', { name: 'Add language' })).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Make searchable' }))
  expect(onStart).toHaveBeenLastCalledWith([0])
  fireEvent.click(screen.getByRole('radio', { name: 'All eligible pages (2)' }))
  fireEvent.click(screen.getByRole('button', { name: 'Make searchable' }))
  expect(onStart).toHaveBeenLastCalledWith([0, 2])
  panel.unmount()
  render(<SearchablePanel {...defaults} currentPage={1} onStart={onStart} />)
  expect(screen.getByRole('radio', { name: 'Current page (2)' })).toBeDisabled()
  fireEvent.click(screen.getByRole('button', { name: 'Make searchable' }))
  expect(onStart).toHaveBeenLastCalledWith([0, 2])
})

test('shows cancellation and an empty result without hiding the options', () => {
  localStorage.setItem('pdf-editor.ocr.languages', JSON.stringify(['unsupported']))
  const onStart = vi.fn()
  const { rerender } = render(<SearchablePanel {...defaults} onStart={onStart} status={{ kind: 'cancelled' }} />)
  expect(screen.getByRole('status')).toHaveTextContent('Recognition cancelled')
  rerender(<SearchablePanel {...defaults} onStart={onStart} status={{ kind: 'empty' }} />)
  expect(screen.getByRole('status')).toHaveTextContent('No text recognized')
  fireEvent.click(screen.getByRole('button', { name: 'Make searchable' }))
  expect(onStart).toHaveBeenCalledWith([0])
})

test('scan editing starts recognition explicitly for the current page without asking for languages', () => {
  localStorage.setItem('pdf-editor.ocr.languages', JSON.stringify(['fr-FR', 'en-US']))
  const onStart = vi.fn()
  render(<SearchablePanel {...defaults} editScan currentPage={2} onStart={onStart} />)
  expect(onStart).not.toHaveBeenCalled()
  expect(screen.queryByRole('radio', { name: /All eligible pages/ })).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Recognize current page' }))
  expect(onStart).toHaveBeenCalledWith([2])
})

test('shows queued recognition separately and can cancel it', () => {
  const onCancel = vi.fn()
  render(<SearchablePanel {...defaults} onCancel={onCancel} onStart={vi.fn()}
    status={{ kind: 'running', progress: { stage: 'waiting', completed: 0, total: 1 } }} />)
  expect(screen.getByRole('status')).toHaveTextContent('Waiting for the previous OCR request to finish')
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(onCancel).toHaveBeenCalledTimes(1)
})

test('offers a lower resolution and sends none when automatic', () => {
  const onStart = vi.fn()
  render(<SearchablePanel {...defaults} onStart={onStart} allowFast />)
  const resolution = screen.getByRole('combobox', { name: 'Resolution' })
  expect([...resolution.querySelectorAll('option')].map((option) => option.textContent))
    .toEqual(['Automatic', '200 DPI', '150 DPI'])
  fireEvent.click(screen.getByRole('button', { name: 'Make searchable' }))
  expect(onStart).toHaveBeenLastCalledWith([0])
  fireEvent.change(resolution, { target: { value: '150' } })
  fireEvent.click(screen.getByRole('button', { name: 'Make searchable' }))
  expect(onStart).toHaveBeenLastCalledWith([0], undefined, 150)
})
