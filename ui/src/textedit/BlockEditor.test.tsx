import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import type { TextBlock } from '../api/types'
import { isEditableTarget, matchShortcut } from '../shortcuts'
import { PT_TO_CSS } from '../viewer/layout'
import BlockEditor from './BlockEditor'

const block: TextBlock = {
  id: 3, page: 0, revision: 2, confidence: 1, editable: true, reasons: [],
  lineHeightPt: 15, rect: { x: 54, y: 30, w: 75, h: 30 },
  content: { paragraphs: [{
    kind: { type: 'plain' }, align: 'left', runs: [{ text: 'Original', style: {
      family: 'Noto Sans', cssFamily: '"Noto Sans", sans-serif', sizePt: 12,
      bold: false, italic: false, underline: false, color: '#000000',
    } }],
  }] },
}

afterEach(cleanup)

// ProseMirror resolves `Mod` from the platform: Cmd on macOS, Ctrl elsewhere (jsdom).
const mod = /Mac|iP(hone|[oa]d)/.test(navigator.platform) ? { metaKey: true } : { ctrlKey: true }

function mount() {
  const handlers = { onReady: vi.fn(), onCancel: vi.fn(), onCommit: vi.fn(), onChange: vi.fn() }
  render(<>
    <BlockEditor block={block} scale={PT_TO_CSS * 1.5} {...handlers} />
    <div data-text-toolbar><button>Keep editing</button></div>
    <button>Outside</button>
  </>)
  return { ...handlers, field: screen.getByRole('textbox', { name: 'Edit PDF text' }) }
}

test('positions the overlay over the block at the zoom', () => {
  const { field } = mount()
  const wrapper = field.closest<HTMLElement>('.block-editor')
  expect(wrapper).toHaveStyle({ left: '108px', top: '60px', transform: 'scale(1.5)' })
  expect(wrapper?.style.width).toBe('75pt')
  expect(wrapper?.style.lineHeight).toBe('1.25')
})

test('Escape cancels and Mod-Enter commits the current doc', () => {
  const { field, onCancel, onCommit, onReady } = mount()
  fireEvent.keyDown(field, { key: 'Escape' })
  expect(onCancel).toHaveBeenCalledOnce()
  expect(onCommit).not.toHaveBeenCalled()
  onReady.mock.lastCall?.[0].commands.insertContent('Changed')
  fireEvent.keyDown(field, { key: 'Enter', ...mod })
  expect(onCommit).toHaveBeenCalledOnce()
  expect(JSON.stringify(onCommit.mock.lastCall?.[0])).toContain('Changed')
})

test('platform Mod-Enter commits without inserting a hard break', () => {
  const { field, onCommit, onReady } = mount()
  const editor = onReady.mock.lastCall?.[0]
  expect(fireEvent.keyDown(field, { key: 'Enter', ...mod })).toBe(false)
  expect(onCommit).toHaveBeenCalledOnce()
  expect(JSON.stringify(onCommit.mock.lastCall?.[0])).not.toContain('hardBreak')
  expect(JSON.stringify(editor.getJSON())).not.toContain('hardBreak')
})

test('Mod-Enter and Escape do nothing while a commit is in flight', () => {
  const handlers = { onReady: vi.fn(), onCancel: vi.fn(), onCommit: vi.fn() }
  render(<BlockEditor block={block} scale={PT_TO_CSS} submitting {...handlers} />)
  const field = screen.getByRole('textbox', { name: 'Edit PDF text' })
  fireEvent.keyDown(field, { key: 'Enter', ...mod })
  fireEvent.keyDown(field, { key: 'Escape' })
  expect(handlers.onCommit).not.toHaveBeenCalled()
  expect(handlers.onCancel).not.toHaveBeenCalled()
  expect(JSON.stringify(handlers.onReady.mock.lastCall?.[0].getJSON())).not.toContain('hardBreak')
})

function listDoc(...texts: string[]) {
  return { type: 'doc', content: [{ type: 'bulletList', content: texts.map((text) => ({
    type: 'listItem', content: [{ type: 'paragraph', content: [{ type: 'text', text }] }],
  })) }] }
}

test('Tab leaves a plain paragraph for the next control', () => {
  const { field } = mount()
  expect(fireEvent.keyDown(field, { key: 'Tab' })).toBe(true)
})

test('Tab nests the current list item one level, Shift-Tab lifts it, and focus stays in the editor', () => {
  const { field, onReady } = mount()
  const editor = onReady.mock.lastCall?.[0]
  editor.commands.setContent(listDoc('Item 1', 'Item 2'))
  editor.commands.setTextSelection(editor.state.doc.content.size - 2)
  expect(fireEvent.keyDown(field, { key: 'Tab' })).toBe(false)
  const nested = editor.getJSON().content[0].content[0].content[1]
  expect(nested.type).toBe('bulletList')
  expect(fireEvent.keyDown(field, { key: 'Tab', shiftKey: true })).toBe(false)
  expect(editor.getJSON().content[0].content).toHaveLength(2)
})

test('Tab on the first item and beyond the fourth level changes nothing but is still handled', () => {
  const { field, onReady } = mount()
  const editor = onReady.mock.lastCall?.[0]
  editor.commands.setContent(listDoc('Item 1', 'Item 2'))
  editor.commands.setTextSelection(3)
  const before = JSON.stringify(editor.getJSON())
  expect(fireEvent.keyDown(field, { key: 'Tab' })).toBe(false)
  expect(JSON.stringify(editor.getJSON())).toBe(before)

  const deep = (level: number): Record<string, unknown> => ({
    type: 'listItem',
    content: [{ type: 'paragraph', content: [{ type: 'text', text: `L${level}` }] },
      ...(level < 4 ? [{ type: 'bulletList', content: [deep(level + 1)] }] : [])],
  })
  editor.commands.setContent({ type: 'doc', content: [{ type: 'bulletList', content: [
    deep(1), { type: 'listItem', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'Last' }] }] },
  ] }] })
  editor.commands.setTextSelection(editor.state.doc.content.size - 2)
  expect(fireEvent.keyDown(field, { key: 'Tab' })).toBe(false) // nests Last under L1's list, level 2
  const levelsOf = (node: { content?: unknown[]; type?: string }, level = 0): number =>
    node.type === 'bulletList' ? Math.max(level + 1, ...((node.content ?? []) as never[]).flatMap((item: { content?: unknown[] }) =>
      (item.content ?? []).map((child) => levelsOf(child as never, level + 1)))) : 0
  expect(levelsOf(editor.getJSON().content[0])).toBeLessThanOrEqual(4)
})

test('clicking outside commits except inside the editor or a text toolbar', () => {
  const { field, onCommit } = mount()
  fireEvent.pointerDown(screen.getByRole('button', { name: 'Keep editing' }))
  fireEvent.pointerDown(field)
  expect(onCommit).not.toHaveBeenCalled()
  fireEvent.pointerDown(screen.getByRole('button', { name: 'Outside' }))
  expect(onCommit).toHaveBeenCalledOnce()
})

test('command-Z in the text overlay does not become document undo', () => {
  const { field } = mount()
  expect(matchShortcut({ key: 'z', metaKey: true, shiftKey: false }, isEditableTarget(field))).toBeNull()
})

test('follows the frame it is given instead of the block rect', () => {
  const { container } = render(
    <BlockEditor block={block} scale={PT_TO_CSS} frame={{ x: 50, y: 70, w: 90, h: 20 }}
      onReady={vi.fn()} onCancel={vi.fn()} onCommit={vi.fn()} />,
  )
  const root = container.querySelector('.block-editor') as HTMLElement
  expect(parseFloat(root.style.left)).toBeCloseTo(50 * PT_TO_CSS, 3)
  expect(parseFloat(root.style.top)).toBeCloseTo(70 * PT_TO_CSS, 3)
  expect(root.style.width).toBe('90pt')
  expect(root.style.minHeight).toBe('20pt')
})
