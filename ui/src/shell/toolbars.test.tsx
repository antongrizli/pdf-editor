import { cleanup, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import ShellToolbar from './ShellToolbar'
import type { MarkupTool } from '../markup/markupTools'
import { EditToolbar, PagesToolbar, fileGroups } from './toolbars'

afterEach(cleanup)

test('page actions disabled without a document', () => {
  render(<PagesToolbar hasDoc={false} onPageAction={vi.fn()} />)
  const group = screen.getByRole('toolbar', { name: 'Pages' })
  for (const name of ['Rotate Left', 'Rotate Right', 'Delete', 'Insert Blank', 'Insert from File…', 'Extract…']) {
    expect(within(group).getByRole('button', { name })).toBeDisabled()
  }
})

test('page action buttons report their action', async () => {
  const onPageAction = vi.fn()
  render(<PagesToolbar hasDoc onPageAction={onPageAction} />)
  const group = screen.getByRole('toolbar', { name: 'Pages' })
  const expected: [string, string][] = [
    ['Rotate Left', 'rotateLeft'],
    ['Rotate Right', 'rotateRight'],
    ['Delete', 'delete'],
    ['Insert Blank', 'insertBlankAfter'],
    ['Insert from File…', 'insertFromFile'],
    ['Extract…', 'extract'],
  ]
  for (const [name] of expected) {
    const button = within(group).getByRole('button', { name })
    expect(button).toHaveAttribute('title', name)
    expect(button.querySelector('svg')).toBeInTheDocument()
    expect(button.textContent).toBe('')
    await userEvent.click(button)
  }
  expect(onPageAction.mock.calls.map((c) => c[0])).toEqual(expected.map((e) => e[1]))
})

test('Open stays available without a document and save commands retain their shortcut hints', () => {
  const groups = fileGroups({ hasDoc: false, onOpen: vi.fn(), onSave: vi.fn(), onSaveAs: vi.fn() })
  render(<ShellToolbar label="File" groups={groups} />)
  expect(screen.getByRole('button', { name: 'Open' })).toBeEnabled()
  expect(screen.getByRole('button', { name: 'Open' })).toHaveAttribute('title', 'Open (⌘O)')
  expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled()
  expect(screen.getByRole('button', { name: 'Save As' })).toHaveAttribute('title', 'Save As (⇧⌘S)')
})

test('the File group lists New, Open, Save, Save As and Print in that order, each with its shortcut', () => {
  render(<ShellToolbar label="File" groups={fileGroups({
    hasDoc: true, onNew: vi.fn(), onOpen: vi.fn(), onSave: vi.fn(), onSaveAs: vi.fn(), onPrint: vi.fn(),
  })} />)
  const buttons = within(screen.getByRole('group', { name: 'File' })).getAllByRole('button')
  expect(buttons.map((button) => button.textContent?.trim())).toEqual(['New', 'Open', 'Save', 'Save As', 'Print'])
  expect(screen.getByRole('button', { name: 'Print' })).toHaveAttribute('title', 'Print (⌘P)')
})

test('Print needs a document and waits for an open text block; clicking it reports once', async () => {
  const onPrint = vi.fn()
  const base = { onNew: vi.fn(), onOpen: vi.fn(), onSave: vi.fn(), onSaveAs: vi.fn(), onPrint }
  const { rerender } = render(<ShellToolbar label="File" groups={fileGroups({ hasDoc: false, ...base })} />)
  expect(screen.getByRole('button', { name: 'Print' })).toBeDisabled()
  rerender(<ShellToolbar label="File" groups={fileGroups({ hasDoc: true, editing: true, ...base })} />)
  expect(screen.getByRole('button', { name: 'Print' })).toBeDisabled()
  rerender(<ShellToolbar label="File" groups={fileGroups({ hasDoc: true, ...base })} />)
  await userEvent.click(screen.getByRole('button', { name: 'Print' }))
  expect(onPrint).toHaveBeenCalledOnce()
})

test('the Edit toolbar has the text tools and formatting but no file commands and no Edit Text switch', () => {
  render(<EditToolbar hasDoc editor={null} families={[]} />)
  for (const name of ['New', 'Open', 'Save', 'Save As', 'Print', 'Edit Text']) {
    expect(screen.queryByRole('button', { name }), name).toBeNull()
  }
  expect(screen.getByRole('button', { name: 'Text Box' }).closest('[data-text-toolbar]')).not.toBeNull()
  for (const name of ['Font and style', 'Character formatting', 'Paragraph formatting']) {
    expect(screen.getAllByRole('group', { name })[0]).toHaveAttribute('data-text-toolbar')
  }
})

test('New is the first File command, works without a document and waits for an open block', async () => {
  const onNew = vi.fn()
  const { rerender } = render(<ShellToolbar label="File"
    groups={fileGroups({ hasDoc: false, onNew, onOpen: vi.fn(), onSave: vi.fn(), onSaveAs: vi.fn() })} />)
  const file = screen.getByRole('group', { name: 'File' })
  const first = within(file).getAllByRole('button')[0]
  expect(first).toHaveAccessibleName('New')
  expect(first).toHaveAttribute('title', 'New (⌘N)')
  expect(first).toBeEnabled()
  await userEvent.click(first)
  expect(onNew).toHaveBeenCalledOnce()
  rerender(<ShellToolbar label="File"
    groups={fileGroups({ hasDoc: true, editing: true, onNew, onOpen: vi.fn(), onSave: vi.fn(), onSaveAs: vi.fn() })} />)
  expect(screen.getByRole('button', { name: 'New' })).toBeDisabled()
})

test('Text Box reports its pressed state and needs a document with no open block', async () => {
  const onToggleBoxTool = vi.fn()
  const props = { editor: null, families: [], onToggleBoxTool }
  const { rerender } = render(<EditToolbar hasDoc={false} {...props} />)
  expect(screen.getByRole('button', { name: 'Text Box' })).toBeDisabled()
  rerender(<EditToolbar hasDoc boxTool={false} {...props} />)
  const box = screen.getByRole('button', { name: 'Text Box' })
  expect(box).toBeEnabled()
  expect(box).toHaveAttribute('aria-pressed', 'false')
  await userEvent.click(box)
  expect(onToggleBoxTool).toHaveBeenCalledOnce()
  rerender(<EditToolbar hasDoc boxTool {...props} />)
  expect(screen.getByRole('button', { name: 'Text Box' })).toHaveAttribute('aria-pressed', 'true')
  expect(box.closest('[data-text-toolbar]')).not.toBeNull()
  rerender(<EditToolbar hasDoc editing {...props} />)
  expect(screen.getByRole('button', { name: 'Text Box' })).toBeDisabled()
})

test('the Annotate group is off in Viewing mode and its tools toggle in Editing mode', async () => {
  const onTool = vi.fn()
  const props = { hasDoc: true, editor: null, families: [], markupTool: null as MarkupTool, onMarkupTool: onTool }
  const { rerender } = render(<EditToolbar {...props} readOnly />)
  for (const name of ['Highlight text', 'Underline text', 'Strike out text', 'Select annotations']) {
    expect(screen.getByRole('button', { name })).toBeDisabled()
  }
  rerender(<EditToolbar {...props} markupTool="underline" />)
  expect(screen.getByRole('button', { name: 'Underline text' })).toHaveAttribute('aria-pressed', 'true')
  expect(screen.getByRole('button', { name: 'Highlight text' })).toHaveAttribute('aria-pressed', 'false')
  await userEvent.click(screen.getByRole('button', { name: 'Highlight text' }))
  await userEvent.click(screen.getByRole('button', { name: 'Select annotations' }))
  expect(onTool.mock.calls.map((c) => c[0])).toEqual(['highlight', 'select'])
})

test('without markup props the Annotate group is absent', () => {
  render(<EditToolbar hasDoc editor={null} families={[]} />)
  expect(screen.queryByRole('button', { name: 'Highlight text' })).toBeNull()
})

test('Note, Free text and Draw join the Annotate group with a colour palette', async () => {
  const onTool = vi.fn()
  const props = { hasDoc: true, editor: null, families: [], onMarkupTool: onTool, onMarkupColor: vi.fn(), markupColor: [220, 0, 0] as [number, number, number] }
  const { rerender } = render(<EditToolbar {...props} markupTool={null} readOnly />)
  for (const name of ['Add note', 'Add free text', 'Draw']) expect(screen.getByRole('button', { name })).toBeDisabled()
  rerender(<EditToolbar {...props} markupTool="ink" />)
  expect(screen.getByRole('button', { name: 'Draw' })).toHaveAttribute('aria-pressed', 'true')
  expect(screen.getByRole('group', { name: 'Annotation colour' })).toBeInTheDocument()
  await userEvent.click(screen.getByRole('button', { name: 'Add note' }))
  await userEvent.click(screen.getByRole('button', { name: 'Add free text' }))
  expect(onTool.mock.calls.map((c) => c[0])).toEqual(['note', 'freetext'])
})

test('the Forms group appears only for a form, Fill form and Highlight fields toggle', async () => {
  const onFill = vi.fn()
  const onHighlight = vi.fn()
  const { rerender } = render(<EditToolbar hasDoc editor={null} families={[]} />)
  expect(screen.queryByRole('button', { name: 'Fill form' })).toBeNull()
  rerender(<EditToolbar hasDoc editor={null} families={[]} hasForm fillingForm onFillForm={onFill} highlightFields onHighlightFields={onHighlight} />)
  expect(screen.getByRole('button', { name: 'Fill form' })).toHaveAttribute('aria-pressed', 'true')
  expect(screen.getByRole('button', { name: 'Highlight fields' })).toHaveAttribute('aria-pressed', 'true')
  await userEvent.click(screen.getByRole('button', { name: 'Fill form' }))
  await userEvent.click(screen.getByRole('button', { name: 'Highlight fields' }))
  expect(onFill).toHaveBeenCalledTimes(1)
  expect(onHighlight).toHaveBeenCalledTimes(1)
  rerender(<EditToolbar hasDoc editor={null} families={[]} hasForm onFillForm={onFill} onHighlightFields={onHighlight} readOnly />)
  expect(screen.getByRole('button', { name: 'Fill form' })).toBeDisabled()
})

test('the Insert group offers an image file chooser only in Editing mode', async () => {
  const onImage = vi.fn()
  const { rerender, container } = render(<EditToolbar hasDoc editor={null} families={[]} onInsertImage={onImage} readOnly />)
  expect(screen.getByRole('button', { name: 'Insert image' })).toBeDisabled()
  rerender(<EditToolbar hasDoc editor={null} families={[]} onInsertImage={onImage} />)
  expect(screen.getByRole('button', { name: 'Insert image' })).toBeEnabled()
  const input = container.querySelector('input[type="file"]') as HTMLInputElement
  expect(input.accept).toMatch(/image\/png/)
  const file = new File([new Uint8Array(4)], 'a.png', { type: 'image/png' })
  await userEvent.upload(input, file)
  expect(onImage).toHaveBeenCalledWith(file)
})

test('the four Insert shapes follow edit permissions', async () => {
  const onMarkupTool = vi.fn()
  const props = { hasDoc: true, editor: null, families: [], onMarkupTool }
  const { rerender } = render(<EditToolbar {...props} readOnly />)
  const shapes = ['Line', 'Arrow', 'Rectangle', 'Ellipse'] as const
  for (const name of shapes) expect(screen.getByRole('button', { name })).toBeDisabled()
  rerender(<EditToolbar {...props} />)
  await userEvent.setup().click(screen.getByRole('button', { name: 'Arrow' }))
  expect(onMarkupTool).toHaveBeenCalledWith('arrow')
})
