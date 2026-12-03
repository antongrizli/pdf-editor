import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import PageMenu from './PageMenu'

afterEach(cleanup)

const ORDER = [
  'Rotate Left',
  'Rotate Right',
  'Insert Blank Page Before',
  'Insert Blank Page After',
  'Insert Pages from File…',
  'Extract Pages…',
  'Delete Pages',
]

function setup() {
  const onAction = vi.fn()
  const onClose = vi.fn()
  render(<PageMenu x={10} y={20} onAction={onAction} onClose={onClose} />)
  return { onAction, onClose }
}

test('menu items in order, first focused', () => {
  setup()
  expect(screen.getByRole('menu')).toBeInTheDocument()
  const items = screen.getAllByRole('menuitem')
  expect(items.map((i) => i.textContent)).toEqual(ORDER)
  expect(items[0]).toHaveFocus()
})

test('Escape closes', async () => {
  const { onAction, onClose } = setup()
  await userEvent.keyboard('{Escape}')
  expect(onClose).toHaveBeenCalledTimes(1)
  expect(onAction).not.toHaveBeenCalled()
})

test('choosing an item runs it then closes', async () => {
  const { onAction, onClose } = setup()
  await userEvent.click(screen.getByRole('menuitem', { name: 'Rotate Right' }))
  expect(onAction).toHaveBeenCalledWith('rotateRight')
  expect(onClose).toHaveBeenCalledTimes(1)
  expect(onAction.mock.invocationCallOrder[0]).toBeLessThan(onClose.mock.invocationCallOrder[0])
})

test('arrow keys move focus', async () => {
  setup()
  const items = screen.getAllByRole('menuitem')
  await userEvent.keyboard('{ArrowDown}')
  expect(items[1]).toHaveFocus()
  await userEvent.keyboard('{ArrowUp}{ArrowUp}')
  expect(items[items.length - 1]).toHaveFocus()
  await userEvent.keyboard('{ArrowDown}')
  expect(items[0]).toHaveFocus()
})

test('Enter on the focused item chooses it', async () => {
  const { onAction, onClose } = setup()
  await userEvent.keyboard('{ArrowUp}{Enter}')
  expect(onAction).toHaveBeenCalledWith('delete')
  expect(onClose).toHaveBeenCalledTimes(1)
})

test('click outside closes', async () => {
  const onClose = vi.fn()
  render(
    <>
      <button type="button">outside</button>
      <PageMenu x={10} y={20} onAction={() => {}} onClose={onClose} />
    </>,
  )
  await userEvent.click(screen.getByRole('button', { name: 'outside' }))
  expect(onClose).toHaveBeenCalledTimes(1)
})

test('focus returns to the previously focused element on unmount', () => {
  render(<button type="button">opener</button>)
  const opener = screen.getByRole('button', { name: 'opener' })
  opener.focus()
  const { unmount } = render(<PageMenu x={0} y={0} onAction={() => {}} onClose={() => {}} />)
  expect(screen.getAllByRole('menuitem')[0]).toHaveFocus()
  unmount()
  expect(opener).toHaveFocus()
})
