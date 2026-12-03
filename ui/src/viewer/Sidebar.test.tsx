import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import { afterEach, expect, test } from 'vitest'
import Sidebar from './Sidebar'

function Harness() {
  const [tab, setTab] = useState<'pages' | 'outline'>('pages')
  return <Sidebar tab={tab} onTab={setTab} pages={<p>PAGES</p>} outline={<p>OUTLINE</p>} />
}

afterEach(cleanup)

test('switches tabs', async () => {
  render(<Harness />)
  expect(screen.getByRole('tab', { name: 'Pages' })).toHaveAttribute('aria-selected', 'true')
  expect(screen.getByText('PAGES')).toBeVisible()
  await userEvent.click(screen.getByRole('tab', { name: 'Outline' }))
  expect(screen.getByRole('tab', { name: 'Outline' })).toHaveAttribute('aria-selected', 'true')
  expect(screen.getByText('OUTLINE')).toBeVisible()
  expect(screen.getByText('PAGES')).not.toBeVisible()
  expect(screen.getAllByRole('tabpanel')).toHaveLength(1)
})
