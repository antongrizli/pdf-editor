import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test } from 'vitest'
import MenuPopup from './MenuPopup'

afterEach(cleanup)

test('arrow navigation skips disabled menu items', async () => {
  const user = userEvent.setup()
  render(<MenuPopup x={0} y={0} label="Test" items={[
    { id: 'a', label: 'A', disabled: true },
    { id: 'b', label: 'B' },
    { id: 'c', label: 'C' },
  ]} onSelect={() => {}} onClose={() => {}} />)
  const b = screen.getByRole('menuitem', { name: 'B' })
  expect(b).toHaveFocus()
  await user.keyboard('{ArrowDown}')
  expect(screen.getByRole('menuitem', { name: 'C' })).toHaveFocus()
  await user.keyboard('{ArrowDown}')
  expect(b).toHaveFocus()
})
