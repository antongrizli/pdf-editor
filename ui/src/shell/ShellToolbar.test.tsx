import { cleanup, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import ShellToolbar from './ShellToolbar'
import { EditToolbar } from './toolbars'
import type { ToolbarGroup } from './ShellToolbar'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

function fixture(onClick = vi.fn()): ToolbarGroup[] {
  return [
    { id: 'first', label: 'First', actions: [
      { id: 'a', label: 'A', icon: 'save', onClick },
      { id: 'b', label: 'B', icon: 'save', onClick, disabled: true },
    ] },
    { id: 'second', label: 'Second', actions: [{ id: 'c', label: 'C', icon: 'save', onClick }] },
  ]
}

test('the toolbar has one tab stop and skips disabled actions with arrow keys', async () => {
  const user = userEvent.setup()
  const onClick = vi.fn()
  render(<ShellToolbar label="Test" groups={fixture(onClick)} />)
  const toolbar = screen.getByRole('toolbar', { name: 'Test' })
  const a = within(toolbar).getByRole('button', { name: 'A' })
  const c = within(toolbar).getByRole('button', { name: 'C' })
  expect(within(toolbar).queryByRole('button', { name: 'More actions' })).not.toBeInTheDocument()
  await user.tab()
  expect(a).toHaveFocus()
  await user.keyboard('{ArrowRight}')
  expect(c).toHaveFocus()
  expect(a.tabIndex).toBe(-1)
  expect(c.tabIndex).toBe(0)
  await user.keyboard('{ArrowRight}')
  expect(a).toHaveFocus()
  await user.keyboard('{End}')
  expect(c).toHaveFocus()
  await user.keyboard('{Home}{Enter}')
  expect(a).toHaveFocus()
  expect(onClick).toHaveBeenCalledTimes(1)
})

test('overflow actions stay reachable and return focus to the trigger', async () => {
  vi.stubGlobal('ResizeObserver', class {
    constructor(private callback: ResizeObserverCallback) {}
    observe(target: Element) {
      if (target.getAttribute('role') === 'toolbar') {
        this.callback([{ target, contentRect: { width: 150 } } as ResizeObserverEntry], this as unknown as ResizeObserver)
      }
    }
    disconnect() {}
  })
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    return new DOMRect(0, 0, this.hasAttribute('data-measure-group') ? 100 : 0, 0)
  })
  const user = userEvent.setup()
  const onClick = vi.fn()
  render(<ShellToolbar label="Test" groups={fixture(onClick)} />)
  expect(screen.getByRole('group', { name: 'First' })).toBeInTheDocument()
  expect(screen.queryByRole('group', { name: 'Second' })).not.toBeInTheDocument()
  const more = screen.getByRole('button', { name: 'More actions' })
  await user.click(more)
  const menu = screen.getByRole('menu', { name: 'More actions' })
  const c = within(menu).getByRole('menuitem', { name: 'C' })
  expect(c).toHaveFocus()
  await user.keyboard('{Enter}')
  expect(onClick).toHaveBeenCalledTimes(1)
  expect(menu).not.toBeInTheDocument()
  expect(more).toHaveFocus()
})

test('Edit tools and formatting remain visible in a narrow window', async () => {
  vi.stubGlobal('ResizeObserver', class {
    constructor(private callback: ResizeObserverCallback) {}
    observe(target: Element) {
      if (target.getAttribute('role') === 'toolbar') {
        this.callback([{ target, contentRect: { width: 560 } } as ResizeObserverEntry], this as unknown as ResizeObserver)
      }
    }
    disconnect() {}
  })
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    return new DOMRect(0, 0, this.hasAttribute('data-measure-group') ? 450 : 0, 0)
  })
  const user = userEvent.setup()
  render(<EditToolbar hasDoc editor={null} families={[]} onMarkupTool={vi.fn()} />)
  const styling = screen.getByRole('group', { name: 'Text styling' })
  const size = within(styling).getByRole('spinbutton', { name: 'Font size' })
  expect(size).toBeVisible()
  expect(size).toBeDisabled()
  expect(within(styling).getByRole('combobox', { name: 'Saved styles' })).toBeVisible()

  const toolbar = screen.getByRole('toolbar', { name: 'Edit' })
  for (const name of ['Highlight text', 'Add note', 'Select annotations', 'Arrow']) {
    expect(within(toolbar).getByRole('button', { name })).toBeVisible()
  }
  expect(screen.queryByRole('button', { name: 'More actions' })).not.toBeInTheDocument()
  await user.click(within(toolbar).getByRole('button', { name: 'Highlight text' }))
  expect(size).toBeVisible()
})
