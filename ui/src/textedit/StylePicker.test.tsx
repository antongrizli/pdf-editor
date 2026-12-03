import { Editor } from '@tiptap/core'
import StarterKit from '@tiptap/starter-kit'
import { TextStyleKit } from '@tiptap/extension-text-style'
import TextAlign from '@tiptap/extension-text-align'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, expect, test } from 'vitest'
import StylePicker from './StylePicker'
import { savePresets, STYLES_KEY, stylesStore } from './styles'

let editor: Editor | undefined
beforeEach(() => { localStorage.clear(); stylesStore.reload() })
afterEach(() => { cleanup(); editor?.destroy(); editor = undefined })

const make = () => {
  editor = new Editor({
    extensions: [StarterKit, TextStyleKit, TextAlign.configure({ types: ['heading', 'paragraph'] })],
    content: '<p>Sample text</p>',
  })
  editor.commands.setTextSelection({ from: 1, to: 7 })
  return editor
}

test('without an editor the style controls are disabled', () => {
  render(<StylePicker editor={null} />)
  expect(screen.getByRole('button', { name: 'Apply style' })).toBeDisabled()
  expect(screen.getByRole('button', { name: 'Save as style' })).toBeDisabled()
  expect(screen.getByLabelText('Saved styles')).toBeDisabled()
})

test('saves the current formatting as a named style that lasts', () => {
  render(<StylePicker editor={make()} />)
  const save = screen.getByRole('button', { name: 'Save as style' })
  expect(save).toBeDisabled() // a name is needed
  fireEvent.change(screen.getByLabelText('New style name'), { target: { value: 'Caption' } })
  fireEvent.click(save)
  expect(within(screen.getByLabelText('Saved styles')).getByRole('option', { name: 'Caption' })).toBeInTheDocument()
  expect(localStorage.getItem(STYLES_KEY)).toContain('Caption')
  expect(screen.getByLabelText('New style name')).toHaveValue('')
})

test('applies and deletes the chosen style', () => {
  savePresets([{ id: 'a', name: 'Big', family: 'Georgia', sizePt: 30, bold: true, italic: false, color: '#112233', align: 'right' }])
  stylesStore.reload()
  const target = make()
  render(<StylePicker editor={target} />)
  fireEvent.change(screen.getByLabelText('Saved styles'), { target: { value: 'a' } })
  fireEvent.click(screen.getByRole('button', { name: 'Apply style' }))
  expect(JSON.stringify(target.getJSON())).toContain('"fontSize":"30pt"')
  fireEvent.click(screen.getByRole('button', { name: 'Delete style' }))
  expect(within(screen.getByLabelText('Saved styles')).queryByRole('option', { name: 'Big' })).not.toBeInTheDocument()
  expect(localStorage.getItem(STYLES_KEY)).toBe('[]')
})

test('says when the saved styles could not be read', () => {
  localStorage.setItem(STYLES_KEY, '{broken')
  stylesStore.reload()
  render(<StylePicker editor={null} />)
  expect(screen.getByRole('note')).toHaveTextContent('Saved styles could not be read')
})

test('every copy of the picker sees a style saved in another', () => {
  const target = make()
  render(<><StylePicker editor={target} /><StylePicker editor={null} /></>)
  const [first, second] = screen.getAllByLabelText('New style name')
  fireEvent.change(first, { target: { value: 'Shared' } })
  fireEvent.click(screen.getAllByRole('button', { name: 'Save as style' })[0])
  void second
  const lists = screen.getAllByLabelText('Saved styles')
  for (const list of lists) expect(within(list).getByRole('option', { name: 'Shared' })).toBeInTheDocument()
  act(() => stylesStore.reload())
  expect(within(lists[1]).getByRole('option', { name: 'Shared' })).toBeInTheDocument()
})
