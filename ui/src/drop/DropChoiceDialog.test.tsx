import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import DropChoiceDialog from './DropChoiceDialog'

afterEach(cleanup)

function setup(names = ['a.pdf']) {
  const onNewWindow = vi.fn()
  const onHere = vi.fn()
  const onCancel = vi.fn()
  const utils = render(<DropChoiceDialog names={names} onNewWindow={onNewWindow} onHere={onHere} onCancel={onCancel} />)
  return { onNewWindow, onHere, onCancel, ...utils }
}

test('the ask dialog focuses its default button and Escape cancels', async () => {
  const user = userEvent.setup()
  const { onCancel } = setup()
  const dlg = screen.getByRole('dialog', { name: 'Open a.pdf?' })
  expect(dlg).toHaveAttribute('aria-modal', 'true')
  expect(dlg).toHaveAccessibleDescription('A document is already open in this window.')
  const newWindow = screen.getByRole('button', { name: 'Open in New Window' })
  expect(newWindow).toHaveFocus()
  await user.tab()
  expect(screen.getByRole('button', { name: 'Open Here' })).toHaveFocus()
  await user.tab()
  expect(screen.getByRole('button', { name: 'Cancel' })).toHaveFocus()
  await user.tab()
  expect(newWindow).toHaveFocus()
  await user.tab({ shift: true })
  expect(screen.getByRole('button', { name: 'Cancel' })).toHaveFocus()
  await user.keyboard('{Escape}')
  expect(onCancel).toHaveBeenCalledTimes(1)
})

test('several files are named by count', () => {
  setup(['a.pdf', 'b.pdf', 'c.pdf'])
  expect(screen.getByRole('dialog', { name: 'Open 3 PDFs?' })).toBeInTheDocument()
})

test('each button reports its choice', async () => {
  const user = userEvent.setup()
  const { onNewWindow, onHere, onCancel } = setup()
  await user.click(screen.getByRole('button', { name: 'Open in New Window' }))
  await user.click(screen.getByRole('button', { name: 'Open Here' }))
  await user.click(screen.getByRole('button', { name: 'Cancel' }))
  expect([onNewWindow, onHere, onCancel].map((f) => f.mock.calls.length)).toEqual([1, 1, 1])
})

test('focus returns where it was when the dialog closes', () => {
  const outside = document.createElement('button')
  document.body.append(outside)
  outside.focus()
  const { unmount } = setup()
  expect(outside).not.toHaveFocus()
  unmount()
  expect(outside).toHaveFocus()
  outside.remove()
})
