import { Editor } from '@tiptap/core'
import { expect, test } from 'vitest'
import type { TextBlock } from '../api/types'
import { blockToDoc, draftBlock, hasVisibleText, isSameContent, toPdfEditorDoc } from './blockDoc'
import { editorExtensions } from './extensions'

const style = {
  family: 'Noto Sans', cssFamily: '"Noto Sans", sans-serif', sizePt: 12,
  bold: true, italic: true, underline: true, color: '#754312',
}
export const block: TextBlock = {
  id: 3, page: 0, revision: 2, confidence: 1, editable: true, reasons: [],
  lineHeightPt: 14.4, rect: { x: 54, y: 30, w: 75, h: 30 },
  content: { paragraphs: [{
    kind: { type: 'heading', level: 2 }, align: 'center', runs: [{ text: 'First\nSecond', style }],
  }, ...[2, 3].map((number) => ({
    kind: { type: 'ordered' as const, number }, align: 'left' as const, runs: [{ text: `Item ${number}`, style }],
  }))] },
}

test('maps runs to marks, hard breaks, heading alignment and ordered list items', () => {
  const content = blockToDoc(block).content ?? []
  expect(content[0]).toMatchObject({ type: 'heading', attrs: { level: 2, textAlign: 'center' } })
  expect(content[0].content?.map((node) => node.type)).toEqual(['text', 'hardBreak', 'text'])
  expect(content[0].content?.[0].marks).toEqual(expect.arrayContaining([
    { type: 'bold' }, { type: 'italic' }, { type: 'underline' },
    { type: 'textStyle', attrs: { fontFamily: '"Noto Sans", sans-serif', fontSize: '12pt', color: '#754312' } },
  ]))
  expect(content[1]).toMatchObject({
    type: 'orderedList', attrs: { start: 2 }, content: [{ type: 'listItem' }, { type: 'listItem' }],
  })
})

test('matches the TipTap round trip and detects a one-character change', () => {
  const initial = blockToDoc(block)
  const editor = new Editor({ extensions: editorExtensions(), content: initial })
  try {
    const current = toPdfEditorDoc(editor.getJSON())
    expect(current.content?.[1].attrs).toEqual({ start: 2 })
    expect(isSameContent(initial, current)).toBe(true)
    editor.commands.insertContent('x')
    expect(isSameContent(initial, toPdfEditorDoc(editor.getJSON()))).toBe(false)
  } finally {
    editor.destroy()
  }
})

test('writes explicit normal style without replacing the heading bold default', () => {
  const children = [{ type: 'text', text: 'Regular' }]
  const content = toPdfEditorDoc({ type: 'doc', content: [
    { type: 'paragraph', content: children },
    { type: 'heading', attrs: { level: 2 }, content: children },
  ] }).content
  expect(content?.[0].content?.[0].marks).toEqual([{
    type: 'textStyle', attrs: { bold: false, italic: false },
  }])
  expect(content?.[1].content?.[0].marks).toEqual([{
    type: 'textStyle', attrs: { italic: false },
  }])
})

const headingOnly: TextBlock = { ...block, content: { paragraphs: [block.content.paragraphs[0]] } }
const listOnly: TextBlock = { ...block, content: { paragraphs: block.content.paragraphs.slice(1) } }

test.each([['heading', headingOnly], ['list', listOnly]])('a %s block gains no trailing paragraph', (_, source) => {
  const initial = blockToDoc(source)
  const editor = new Editor({ extensions: editorExtensions(), content: initial })
  try {
    editor.commands.insertContentAt(editor.state.doc.content.size - 1, 'x')
    editor.commands.undo()
    expect(editor.getJSON().content?.length).toBe(initial.content?.length)
    expect(isSameContent(initial, editor.getJSON())).toBe(true)
  } finally {
    editor.destroy()
  }
})

test('drops trailing empty paragraphs but keeps one', () => {
  const text = { type: 'paragraph', content: [{ type: 'text', text: 'Body' }] }
  const empty = { type: 'paragraph', attrs: { textAlign: 'left' } }
  expect(toPdfEditorDoc({ type: 'doc', content: [text, empty, { type: 'paragraph', content: [] }] }).content)
    .toHaveLength(1)
  expect(toPdfEditorDoc({ type: 'doc', content: [empty] }).content).toHaveLength(1)
})

function styled(attrs: Record<string, unknown>) {
  const doc = toPdfEditorDoc({ type: 'doc', content: [{ type: 'paragraph', content: [
    { type: 'text', text: 'Pasted', marks: [{ type: 'bold' }, { type: 'textStyle', attrs }] },
  ] }] })
  return doc.content?.[0].content?.[0].marks?.find((mark) => mark.type === 'textStyle')?.attrs
}

test('normalises pasted sizes, colours and families to what the core accepts', () => {
  expect(styled({ fontSize: '16px', color: 'rgba(255, 0, 0, 0.5)', fontFamily: '' }))
    .toEqual({ fontSize: '12pt', color: '#ff0000', italic: false })
  expect(styled({ fontSize: '10.5pt', color: 'Navy', fontFamily: 'Georgia, serif' }))
    .toEqual({ fontSize: '10.5pt', color: '#000080', fontFamily: 'Georgia, serif', italic: false })
  expect(styled({ fontSize: '1.2em', color: 'rgb(10 20 30)', fontFamily: '""' }))
    .toEqual({ color: '#0a141e', italic: false })
  expect(styled({ fontSize: 'medium', color: 'transparent' })).toEqual({ italic: false })
  expect(styled({ color: '#ABCD', fontSize: '9' })).toEqual({ color: '#aabbcc', fontSize: '9pt', italic: false })
  expect(styled({ color: 'rgba(0, 0, 0, 0)', fontSize: null })).toEqual({ fontSize: null, italic: false })
})

const para = (text: string) => ({ type: 'paragraph', content: [{ type: 'text', text }] })
const itemText = (item: { content?: { content?: { text?: string }[] }[] }) => item.content?.[0].content?.[0].text

test('keeps pasted nested lists nested and splits multi-paragraph items into separate items', () => {
  const doc = toPdfEditorDoc({ type: 'doc', content: [{ type: 'orderedList', attrs: { start: 3, type: null }, content: [
    { type: 'listItem', content: [para('One'), { type: 'bulletList', content: [
      { type: 'listItem', content: [para('Nested')] },
    ] }] },
    { type: 'listItem', content: [para('Two'), para('Two more')] },
  ] }] })
  const list = doc.content?.[0]
  expect(list?.attrs).toEqual({ start: 3 })
  expect(list?.content?.map(itemText)).toEqual(['One', 'Two', 'Two more'])
  const nested = list?.content?.[0].content?.[1]
  expect(nested?.type).toBe('bulletList')
  expect(nested?.content?.map(itemText)).toEqual(['Nested'])
  expect(list?.content?.[1].content).toHaveLength(1)
})

test('lists deeper than four levels are flattened into the fourth level, keeping every item', () => {
  const nest = (depth: number): Record<string, unknown> => ({
    type: 'bulletList',
    content: [{ type: 'listItem', content: [para(`L${depth}`), ...(depth < 6 ? [nest(depth + 1)] : [])] }],
  })
  const doc = toPdfEditorDoc({ type: 'doc', content: [nest(1)] })
  const texts: string[] = []
  let deepest = 0
  const walk = (list: { content?: { content?: { type?: string; content?: unknown[] }[] }[] }, level: number) => {
    deepest = Math.max(deepest, level)
    for (const item of list.content ?? []) {
      texts.push(itemText(item as never) ?? '')
      for (const child of item.content ?? []) if (child.type === 'bulletList') walk(child as never, level + 1)
    }
  }
  walk(doc.content?.[0] as never, 1)
  expect(deepest).toBe(4)
  expect(texts).toEqual(['L1', 'L2', 'L3', 'L4', 'L5', 'L6'])
})

test('draft boxes start with one empty paragraph and the default style', () => {
  const rect = { x: 72, y: 80, w: 240, h: 40 }
  const draft = draftBlock(1, rect, 7)
  expect(draft).toMatchObject({ id: -1, page: 1, revision: 7, rect, editable: true, lineHeightPt: 14.4 })
  expect(draft.content.paragraphs[0].runs[0].style).toEqual({
    family: 'Noto Sans', cssFamily: '"Noto Sans", sans-serif', sizePt: 12,
    bold: false, italic: false, underline: false, color: '#000000',
  })
  expect(blockToDoc(draft)).toEqual({ type: 'doc', content: [
    { type: 'paragraph', attrs: { textAlign: 'left' }, content: [] },
  ] })
})

test('visible text is found recursively and excludes whitespace', () => {
  for (const text of ['', '  ', ' ']) {
    expect(hasVisibleText({ type: 'doc', content: [{ type: 'text', text }] })).toBe(false)
  }
  expect(hasVisibleText({ type: 'doc', content: [{ type: 'bulletList', content: [
    { type: 'listItem', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'Б' }] }] },
  ] }] })).toBe(true)
})
