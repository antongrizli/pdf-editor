import { Editor } from '@tiptap/core'
import StarterKit from '@tiptap/starter-kit'
import { TextStyleKit } from '@tiptap/extension-text-style'
import TextAlign from '@tiptap/extension-text-align'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import type { TextBlock } from '../api/types'
import { FormatControls } from './FormatControls'
import { FloatingToolbar } from './FloatingToolbar'
import { TextEditControls } from './TextEditControls'

let editor: Editor | undefined

function makeEditor(content = '<p>Sample text</p>') {
  editor = new Editor({
    extensions: [StarterKit, TextStyleKit, TextAlign.configure({ types: ['heading', 'paragraph'] })],
    content,
  })
  editor.commands.setTextSelection({ from: 1, to: 7 })
  return editor
}

afterEach(() => {
  cleanup()
  editor?.destroy()
  editor = undefined
})

test('bold toggles the mark and reflects its pressed state', () => {
  const editor = makeEditor()
  render(<FormatControls editor={editor} families={[]} />)

  const bold = screen.getByRole('button', { name: 'Bold' })
  expect(bold).toHaveAttribute('aria-pressed', 'false')
  fireEvent.click(bold)
  expect(editor.isActive('bold')).toBe(true)
  expect(bold).toHaveAttribute('aria-pressed', 'true')
  fireEvent.click(bold)
  expect(editor.isActive('bold')).toBe(false)
})

test('size input applies point sizes and ignores sizes outside 1 to 500', () => {
  const editor = makeEditor()
  render(<FormatControls editor={editor} families={[]} />)
  const input = screen.getByRole('spinbutton', { name: 'Font size' })

  fireEvent.change(input, { target: { value: '11.5' } })
  expect(editor.getAttributes('textStyle').fontSize).toBe('11.5pt')
  for (const value of ['0', '600']) {
    fireEvent.change(input, { target: { value } })
    expect(editor.getAttributes('textStyle').fontSize).toBe('11.5pt')
  }
})

test('family select includes the block families and applies the matching CSS fallback', () => {
  const editor = makeEditor('<p><span style="font-family: Unlisted">Sample text</span></p>')
  render(<FormatControls editor={editor} families={['Times New Roman', 'Noto Sans Mono']} />)
  const family = screen.getByRole('combobox', { name: 'Font family' })

  expect(family).toHaveValue('Unlisted')
  expect(screen.getByRole('option', { name: 'Unlisted' })).toBeInTheDocument()
  fireEvent.change(family, { target: { value: 'Times New Roman' } })
  expect(editor.getAttributes('textStyle').fontFamily).toBe('"Times New Roman", "Liberation Serif", "Noto Serif", serif')
  fireEvent.change(family, { target: { value: 'Noto Sans Mono' } })
  expect(editor.getAttributes('textStyle').fontFamily).toBe('"Noto Sans Mono", monospace')
})

test('style select switches between a paragraph and heading 2', () => {
  const editor = makeEditor()
  render(<FormatControls editor={editor} families={[]} />)
  const style = screen.getByRole('combobox', { name: 'Paragraph style' })

  fireEvent.change(style, { target: { value: '2' } })
  expect(editor.isActive('heading', { level: 2 })).toBe(true)
  fireEvent.change(style, { target: { value: 'normal' } })
  expect(editor.isActive('paragraph')).toBe(true)
})

test('Edit tab controls are disabled without an editor and drive the current editor', () => {
  const { rerender } = render(<TextEditControls editor={null} families={[]} />)
  expect(screen.getByRole('button', { name: 'Italic' })).toBeDisabled()
  expect(screen.getByRole('combobox', { name: 'Font family' })).toBeDisabled()

  const editor = makeEditor()
  rerender(<TextEditControls editor={editor} families={[]} />)
  const italic = screen.getByRole('button', { name: 'Italic' })
  expect(italic.closest('[data-text-toolbar]')).not.toBeNull()
  fireEvent.click(italic)
  expect(editor.isActive('italic')).toBe(true)
})

test('the floating bar has no formatting controls and uses the space above or the preview extent below', () => {
  const rect = { x: 10, y: 15, w: 250, h: 20 }
  const props = {
    block: { rect } as TextBlock,
    previewRect: { ...rect, h: 30 },
    scale: 2,
    onDone: vi.fn(),
    onCancel: vi.fn(),
    onDelete: vi.fn(),
  }
  const { rerender } = render(<FloatingToolbar {...props} />)
  const toolbar = screen.getByRole('toolbar', { name: 'Text actions' })

  expect(toolbar).toHaveStyle({ left: '20px', top: '104px' })
  expect(toolbar).toHaveAttribute('data-text-toolbar')
  // The main Edit toolbar already holds every formatting control.
  for (const name of ['Bold', 'Italic', 'Underline', 'Font family', 'Font size', 'Align left']) {
    expect(screen.queryByRole('button', { name }) ?? screen.queryByLabelText(name), name).toBeNull()
  }

  rerender(<FloatingToolbar {...props} block={{ rect: { ...rect, y: 80 } } as TextBlock} />)
  expect(toolbar).toHaveStyle({ top: '146px', transform: 'translateY(-100%)' })
  fireEvent.click(screen.getByRole('button', { name: 'Done' }))
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(props.onDone).toHaveBeenCalledOnce()
  expect(props.onCancel).toHaveBeenCalledOnce()
})

test('Done, Cancel and Delete are icon buttons with names and tooltips', () => {
  render(<FloatingToolbar block={{ rect: { x: 10, y: 60, w: 250, h: 20 } } as TextBlock} previewRect={null} scale={1}
    onDone={vi.fn()} onCancel={vi.fn()} onDelete={vi.fn()} />)
  for (const [name, title] of [['Done', /Done/], ['Cancel', /Cancel/], ['Delete text block', /Delete/]] as const) {
    const button = screen.getByRole('button', { name })
    expect(button.querySelector('svg'), name).not.toBeNull()
    expect(button.textContent, `${name} shows no text`).toBe('')
    expect(button.getAttribute('title'), name).toMatch(title)
  }
})

test('Delete calls onDelete and is disabled during a submission', () => {
  const onDelete = vi.fn()
  const props = {
    block: { rect: { x: 10, y: 60, w: 250, h: 20 } } as TextBlock,
    previewRect: null, scale: 1, onDone: vi.fn(), onCancel: vi.fn(), onDelete,
  }
  const { rerender } = render(<FloatingToolbar {...props} />)
  fireEvent.click(screen.getByRole('button', { name: 'Delete text block' }))
  expect(onDelete).toHaveBeenCalledOnce()
  rerender(<FloatingToolbar {...props} submitting />)
  expect(screen.getByRole('button', { name: 'Delete text block' })).toBeDisabled()
})
