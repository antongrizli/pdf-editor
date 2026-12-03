import { Editor } from '@tiptap/core'
import StarterKit from '@tiptap/starter-kit'
import { TextStyleKit } from '@tiptap/extension-text-style'
import TextAlign from '@tiptap/extension-text-align'
import { afterEach, expect, test } from 'vitest'
import { applyPreset, loadPresets, parsePresets, presetFromEditor, savePresets, STYLES_KEY } from './styles'
import type { StylePreset } from './styles'

let editor: Editor | undefined
afterEach(() => { editor?.destroy(); editor = undefined; localStorage.clear() })

function makeEditor(content: string) {
  editor = new Editor({
    extensions: [StarterKit, TextStyleKit, TextAlign.configure({ types: ['heading', 'paragraph'] })],
    content,
  })
  return editor
}

const heading: StylePreset = {
  id: 'h', name: 'Heading', family: 'Georgia', sizePt: 18, bold: true, italic: false, color: '#112233', align: 'center',
}

test('presets round-trip through storage', () => {
  savePresets([heading])
  expect(loadPresets()).toEqual({ presets: [heading], corrupt: false })
})

test('a corrupt store loads as empty and says so; a missing one is simply empty', () => {
  expect(loadPresets()).toEqual({ presets: [], corrupt: false })
  localStorage.setItem(STYLES_KEY, '{not json')
  expect(loadPresets()).toEqual({ presets: [], corrupt: true })
  localStorage.setItem(STYLES_KEY, '{"a":1}')
  expect(loadPresets()).toEqual({ presets: [], corrupt: true })
})

test('invalid entries are dropped and valid ones kept', () => {
  const text = JSON.stringify([
    heading,
    { ...heading, id: 'bad-size', sizePt: 0 },
    { ...heading, id: 'bad-color', color: 'red' },
    { ...heading, id: 'no-name', name: '  ' },
    { ...heading, id: 'bad-align', align: 'middle' },
    'junk',
  ])
  expect(parsePresets(text)).toEqual({ presets: [heading], corrupt: false })
})

test('a preset restyles the whole text: family, size, colour, emphasis and alignment', () => {
  const editor = makeEditor('<p>First</p><p>Second</p>')
  applyPreset(editor, heading)
  const json = JSON.stringify(editor.getJSON())
  expect(json).toContain('"fontSize":"18pt"')
  expect(json).toContain('#112233')
  expect(json).toContain('Georgia')
  expect(json).toContain('"type":"bold"')
  expect(editor.getJSON().content?.every((node) => node.attrs?.textAlign === 'center')).toBe(true)
})

test('applying a preset without bold clears bold that was there', () => {
  const editor = makeEditor('<p><strong>Heavy</strong></p>')
  applyPreset(editor, { ...heading, bold: false })
  expect(JSON.stringify(editor.getJSON())).not.toContain('"type":"bold"')
})

test('a preset can be made from the current formatting', () => {
  const editor = makeEditor('<p><strong><span style="font-size: 14pt; color: #aa0000; font-family: Georgia, serif">Hello</span></strong></p>')
  editor.commands.setTextSelection({ from: 1, to: 4 })
  const preset = presetFromEditor(editor, 'Alert', 'id-1')
  expect(preset).toEqual({
    id: 'id-1', name: 'Alert', family: 'Georgia', sizePt: 14, bold: true, italic: false, color: '#aa0000', align: 'left',
  })
})
