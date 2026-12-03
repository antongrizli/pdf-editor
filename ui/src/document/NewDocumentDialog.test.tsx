import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import NewDocumentDialog from './NewDocumentDialog'
import { SIZE_ERROR } from './pageSizes'

afterEach(cleanup)

test('Create defaults to one A4 portrait page', async () => {
  const onCreate = vi.fn()
  render(<NewDocumentDialog onCreate={onCreate} onCancel={vi.fn()} />)
  expect(screen.getByRole('dialog', { name: 'New Document' })).toHaveAttribute('aria-modal', 'true')
  await userEvent.click(screen.getByRole('button', { name: 'Create' }))
  expect(onCreate).toHaveBeenCalledWith({ widthPt: 595.28, heightPt: 841.89, pages: 1 })
})

test('Letter landscape with three pages', async () => {
  const onCreate = vi.fn()
  const user = userEvent.setup()
  render(<NewDocumentDialog onCreate={onCreate} onCancel={vi.fn()} />)
  await user.selectOptions(screen.getByLabelText('Page size'), 'letter')
  await user.click(screen.getByLabelText('Landscape'))
  await user.clear(screen.getByLabelText('Pages'))
  await user.type(screen.getByLabelText('Pages'), '3')
  await user.click(screen.getByRole('button', { name: 'Create' }))
  expect(onCreate).toHaveBeenCalledWith({ widthPt: 792, heightPt: 612, pages: 3 })
})

test('invalid custom dimensions explain the error without creating', async () => {
  const onCreate = vi.fn()
  const user = userEvent.setup()
  render(<NewDocumentDialog onCreate={onCreate} onCancel={vi.fn()} />)
  await user.selectOptions(screen.getByLabelText('Page size'), 'custom')
  await user.clear(screen.getByLabelText('Width'))
  await user.type(screen.getByLabelText('Width'), '1')
  await user.click(screen.getByRole('button', { name: 'Create' }))
  expect(screen.getByRole('alert')).toHaveTextContent(SIZE_ERROR)
  expect(onCreate).not.toHaveBeenCalled()
})

test('Escape cancels and focus stays inside the dialog', async () => {
  const onCancel = vi.fn()
  const user = userEvent.setup()
  render(<NewDocumentDialog onCreate={vi.fn()} onCancel={onCancel} />)
  expect(screen.getByLabelText('Page size')).toHaveFocus()
  await user.tab({ shift: true })
  expect(screen.getByRole('button', { name: 'Create' })).toHaveFocus()
  await user.keyboard('{Escape}')
  expect(onCancel).toHaveBeenCalledTimes(1)
})

test('busy state prevents duplicate Create submissions', async () => {
  const onCreate = vi.fn()
  render(<NewDocumentDialog busy onCreate={onCreate} onCancel={vi.fn()} />)
  expect(screen.getByRole('button', { name: 'Create' })).toBeDisabled()
})

test('closing restores focus to the opening control', async () => {
  const button = document.createElement('button')
  document.body.append(button)
  button.focus()
  const { unmount } = render(<NewDocumentDialog onCreate={vi.fn()} onCancel={vi.fn()} />)
  expect(screen.getByLabelText('Page size')).toHaveFocus()
  unmount()
  expect(button).toHaveFocus()
  button.remove()
})
