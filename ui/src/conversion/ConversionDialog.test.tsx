import { cleanup, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import ConversionDialog from './ConversionDialog'

afterEach(cleanup)

test('converts a selected scope and saves the edited Markdown explicitly', async () => {
  const user = userEvent.setup()
  const load = vi.fn().mockResolvedValue('# Extracted')
  const save = vi.fn().mockResolvedValue(true)
  const rebuild = vi.fn().mockResolvedValue(false)
  render(<ConversionDialog pageCount={4} currentPage={1} selected={[0, 2]}
    onLoad={load} onSave={save} onRebuild={rebuild} onClose={vi.fn()} />)
  const dialog = screen.getByRole('dialog', { name: 'Convert document' })
  expect(load).not.toHaveBeenCalled()
  await user.selectOptions(within(dialog).getByLabelText('Pages'), 'selected')
  await user.click(within(dialog).getByRole('button', { name: 'Edit Markdown' }))
  expect(load).toHaveBeenCalledWith([0, 2])
  const editor = await within(dialog).findByRole('textbox', { name: 'Markdown' })
  await user.clear(editor)
  await user.type(editor, '# Corrected')
  await user.click(within(dialog).getByRole('button', { name: 'Save Markdown…' }))
  expect(save).toHaveBeenCalledWith([0, 2], 'markdown', '# Corrected')
})

test('a cancelled DOCX save leaves the dialog open and skips Markdown preparation', async () => {
  const user = userEvent.setup()
  const load = vi.fn()
  const save = vi.fn().mockResolvedValue(false)
  const close = vi.fn()
  render(<ConversionDialog pageCount={2} currentPage={1} selected={[]}
    onLoad={load} onSave={save} onRebuild={vi.fn()} onClose={close} />)
  const dialog = screen.getByRole('dialog', { name: 'Convert document' })
  await user.selectOptions(within(dialog).getByLabelText('Pages'), 'current')
  const exportButton = within(dialog).getByRole('button', { name: 'Export DOCX…' })
  await user.click(exportButton)
  expect(save).toHaveBeenCalledWith([1], 'docx')
  expect(load).not.toHaveBeenCalled()
  expect(close).not.toHaveBeenCalled()
  await waitFor(() => expect(exportButton).toHaveFocus())
  await user.keyboard('{Escape}')
  expect(close).toHaveBeenCalledOnce()
})
