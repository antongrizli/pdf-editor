import { cleanup, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import TitleStrip from './TitleStrip'

afterEach(cleanup)

const base = {
  hasDoc: true,
  sidebarCollapsed: false,
  onToggleSidebar: () => {},
  search: null,
  zoom: 1,
  fileName: 'a.pdf',
  onZoom: () => {},
  onFitWidth: () => {},
  onUndo: () => {},
  onRedo: () => {},
}

test('undo/redo buttons follow canUndo/canRedo', async () => {
  const onRedo = vi.fn()
  const onUndo = vi.fn()
  render(<TitleStrip {...base} canUndo={false} canRedo={true} dirty={false} onUndo={onUndo} onRedo={onRedo} />)
  expect(screen.getByRole('button', { name: 'Undo' })).toBeDisabled()
  const redo = screen.getByRole('button', { name: 'Redo' })
  expect(redo).toBeEnabled()
  await userEvent.click(redo)
  expect(onRedo).toHaveBeenCalledTimes(1)
  expect(onUndo).not.toHaveBeenCalled()
})

test('dirty indicator', () => {
  const { rerender } = render(<TitleStrip {...base} canUndo canRedo={false} dirty={true} />)
  expect(screen.getByText('a.pdf')).toHaveAttribute('title', 'a.pdf')
  expect(screen.getByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument()
  rerender(<TitleStrip {...base} canUndo canRedo={false} dirty={false} />)
  expect(screen.queryByRole('img', { name: 'Unsaved changes' })).toBeNull()
})


test('zoom, fit width and sidebar controls call the supplied handlers', async () => {
  const onZoom = vi.fn()
  const onFitWidth = vi.fn()
  const onToggleSidebar = vi.fn()
  render(<TitleStrip {...base} canUndo={false} canRedo={false} dirty={false}
    onZoom={onZoom} onFitWidth={onFitWidth} onToggleSidebar={onToggleSidebar} />)
  const user = userEvent.setup()
  expect(screen.getByLabelText('Zoom level')).toHaveTextContent('100%')
  await user.click(screen.getByRole('button', { name: 'Zoom in' }))
  expect(onZoom).toHaveBeenCalledWith(1.25)
  await user.click(screen.getByRole('button', { name: 'Fit Width' }))
  expect(onFitWidth).toHaveBeenCalledOnce()
  const sidebar = screen.getByRole('button', { name: 'Hide sidebar' })
  expect(sidebar).toHaveAttribute('aria-expanded', 'true')
  await user.click(sidebar)
  expect(onToggleSidebar).toHaveBeenCalledOnce()
})

test('the mode switch shows the current mode and reports a change', async () => {
  const onMode = vi.fn()
  render(<TitleStrip {...base} canUndo={false} canRedo={false} dirty={false} mode="editing" onMode={onMode} />)
  const group = screen.getByRole('radiogroup', { name: 'Mode' })
  expect(within(group).getByRole('radio', { name: 'Editing' })).toBeChecked()
  expect(within(group).getByRole('radio', { name: 'Viewing' })).not.toBeChecked()
  await userEvent.click(within(group).getByRole('radio', { name: 'Viewing' }))
  expect(onMode).toHaveBeenCalledWith('viewing')
})

test('the mode switch is disabled without a document', () => {
  render(<TitleStrip {...base} hasDoc={false} canUndo={false} canRedo={false} dirty={false} mode="editing" onMode={() => {}} />)
  expect(screen.getByRole('radio', { name: 'Viewing' })).toBeDisabled()
})
