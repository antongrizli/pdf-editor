import { Editor } from '@tiptap/core'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { editorExtensions } from './extensions'

function typeInto(editor: Editor, text: string) {
  for (const char of text) {
    const { from, to } = editor.state.selection
    const handled = editor.view.someProp('handleTextInput', handler =>
      handler(editor.view, from, to, char, () => editor.state.tr.insertText(char, from, to)),
    )
    if (!handled) editor.view.dispatch(editor.state.tr.insertText(char, from, to))
  }
}

describe('Markdown input rules', () => {
  let editor: Editor

  beforeEach(() => {
    editor = new Editor({ extensions: editorExtensions() })
  })
  afterEach(() => editor.destroy())

  it.each([
    ['**bold** ', 'bold', 'bold'],
    ['*italic* ', 'italic', 'italic'],
    ['_italic_ ', 'italic', 'italic'],
  ])('formats %j', (input, mark, text) => {
    typeInto(editor, input)
    expect(editor.getJSON().content?.[0]?.content?.[0]).toMatchObject({
      type: 'text', text, marks: [{ type: mark }],
    })
  })

  it.each([
    ['# ', 1],
    ['## ', 2],
    ['### ', 3],
  ])('makes a heading for %j', (input, level) => {
    typeInto(editor, input)
    expect(editor.getJSON().content?.[0]).toMatchObject({ type: 'heading', attrs: { level } })
  })

  it.each(['- ', '* '])('starts a bullet list for %j', input => {
    typeInto(editor, input)
    expect(editor.getJSON().content?.[0]).toMatchObject({
      type: 'bulletList', content: [{ type: 'listItem' }],
    })
  })

  it.each([1, 3])('starts an ordered list at %i', start => {
    typeInto(editor, String(start) + '. ')
    expect(editor.getJSON().content?.[0]).toMatchObject({
      type: 'orderedList', attrs: { start }, content: [{ type: 'listItem' }],
    })
  })

  it.each(['#### ', '> ', '```', '---', '~~x~~', '`x`'])('keeps %j as text', input => {
    typeInto(editor, input)
    expect(editor.getJSON().content?.[0]).toMatchObject({
      type: 'paragraph', content: [{ type: 'text', text: input }],
    })
    expect(editor.getJSON().content?.[0]?.content?.[0]?.marks).toBeUndefined()
  })
})
