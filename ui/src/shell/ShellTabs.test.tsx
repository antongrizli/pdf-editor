import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test } from 'vitest'
import ShellTabs from './ShellTabs'
import { SHELL_TABS, useShellTab } from './tabs'

afterEach(cleanup)

function Harness() {
  const [active, setActive] = useShellTab()
  return <ShellTabs active={active} onSelect={setActive}><p>{active} tools</p></ShellTabs>
}

test('compress tab is enabled', () => {
  expect(SHELL_TABS.find((tab) => tab.id === 'compress')).toEqual({ id: 'compress', label: 'Compress' })
})

test('ArrowRight walks File, Edit, Pages, Compress and Settings', async () => {
  const user = userEvent.setup()
  render(<Harness />)
  const tab = (name: string) => screen.getByRole('tab', { name })
  expect(screen.getByRole('tabpanel', { name: 'File' })).toHaveTextContent('file tools')
  await user.tab()
  expect(tab('File')).toHaveFocus()
  for (const name of ['Edit', 'Pages', 'Compress', 'Settings']) {
    await user.keyboard('{ArrowRight}')
    expect(tab(name)).toHaveFocus()
    expect(screen.getByRole('tabpanel', { name })).toHaveTextContent(`${name.toLowerCase()} tools`)
  }
  await user.keyboard('{ArrowRight}')
  expect(tab('File')).toHaveFocus() // wraps around
})
