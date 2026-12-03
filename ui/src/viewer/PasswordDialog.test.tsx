import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import PasswordDialog from './PasswordDialog'

afterEach(cleanup)

function setup(over: Partial<React.ComponentProps<typeof PasswordDialog>> = {}) {
  const onCancel = vi.fn()
  const onSubmit = vi.fn()
  const utils = render(
    <PasswordDialog fileName="a.pdf" wrongPassword={false} onSubmit={onSubmit} onCancel={onCancel} {...over} />,
  )
  return { onCancel, onSubmit, ...utils }
}

test('is a labelled modal dialog', () => {
  setup()
  const dlg = screen.getByRole('dialog', { name: 'Password required' })
  expect(dlg).toHaveAttribute('aria-modal', 'true')
  expect(dlg).toHaveAccessibleDescription('a.pdf is password protected.')
  expect(screen.getByLabelText('Password')).toHaveFocus()
})

test('Escape cancels', async () => {
  const user = userEvent.setup()
  const { onCancel } = setup()
  await user.keyboard('{Escape}')
  expect(onCancel).toHaveBeenCalledTimes(1)
})

test('Tab is trapped', async () => {
  const user = userEvent.setup()
  setup()
  const input = screen.getByLabelText('Password')
  const cancel = screen.getByRole('button', { name: 'Cancel' })
  const open = screen.getByRole('button', { name: 'Open' })
  expect(input).toHaveFocus()
  await user.tab()
  expect(cancel).toHaveFocus()
  await user.tab()
  expect(open).toHaveFocus()
  await user.tab()
  expect(input).toHaveFocus()
  await user.tab({ shift: true })
  expect(open).toHaveFocus()
})

test('wrong password is announced and linked', () => {
  setup({ wrongPassword: true })
  expect(screen.getByRole('alert')).toHaveTextContent('Incorrect password.')
  const input = screen.getByLabelText('Password')
  expect(input).toHaveAttribute('aria-invalid', 'true')
  expect(input).toHaveAccessibleDescription(expect.stringContaining('Incorrect password.'))
})

test('selects the input value when the password turns wrong', async () => {
  const user = userEvent.setup()
  const { rerender } = setup()
  const input = screen.getByLabelText('Password') as HTMLInputElement
  await user.type(input, 'abc')
  rerender(<PasswordDialog fileName="a.pdf" wrongPassword onSubmit={vi.fn()} onCancel={vi.fn()} />)
  expect(input.selectionStart).toBe(0)
  expect(input.selectionEnd).toBe(3)
})

test('restores focus on close', () => {
  const btn = document.createElement('button')
  document.body.appendChild(btn)
  btn.focus()
  const { unmount } = setup()
  expect(screen.getByLabelText('Password')).toHaveFocus()
  unmount()
  expect(btn).toHaveFocus()
  btn.remove()
})

test('custom message', () => {
  setup({ message: 'To insert pages from a.pdf, enter its password.' })
  expect(screen.getByRole('dialog')).toHaveAccessibleDescription('To insert pages from a.pdf, enter its password.')
})

test('submit button says Open by default and takes a custom label', () => {
  const { unmount } = setup()
  expect(screen.getByRole('button', { name: 'Open' })).toHaveAttribute('type', 'submit')
  unmount()
  setup({ submitLabel: 'Insert' })
  expect(screen.getByRole('button', { name: 'Insert' })).toHaveAttribute('type', 'submit')
  expect(screen.queryByRole('button', { name: 'Open' })).toBeNull()
})
