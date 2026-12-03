import { getSchema } from '@tiptap/core'
import type { JSONContent } from '@tiptap/core'
import { Node } from '@tiptap/pm/model'
import type { RectPt, TextBlock, TextRun } from '../api/types'
import { editorExtensions } from './extensions'

function inlineNodes({ text, style }: TextRun): JSONContent[] {
  const marks = [
    { type: 'textStyle', attrs: { fontFamily: style.cssFamily, fontSize: `${style.sizePt}pt`, color: style.color } },
  ] as NonNullable<JSONContent['marks']>
  if (style.bold) marks.push({ type: 'bold' })
  if (style.italic) marks.push({ type: 'italic' })
  if (style.underline) marks.push({ type: 'underline' })
  return text.split('\n').flatMap((text, index) => [
    ...(index > 0 ? [{ type: 'hardBreak', marks }] : []),
    ...(text ? [{ type: 'text', text, marks }] : []),
  ])
}

export function blockToDoc(block: TextBlock): JSONContent {
  const content: JSONContent[] = []
  let previousNumber: number | undefined
  for (const { align, kind, runs } of block.content.paragraphs) {
    const attrs = { textAlign: align }
    const children = runs.flatMap(inlineNodes)
    const paragraph = { type: 'paragraph', attrs, content: children }
    if (kind.type === 'heading') {
      content.push({ type: 'heading', attrs: { ...attrs, level: kind.level }, content: children })
    } else if (kind.type === 'ordered' || kind.type === 'bullet') {
      const listType = kind.type === 'ordered' ? 'orderedList' : 'bulletList'
      const consecutive = kind.type === 'ordered' ? kind.number === (previousNumber ?? 0) + 1 : true
      const last = content.at(-1)
      const item = { type: 'listItem', content: [paragraph] }
      if (last?.type === listType && consecutive) {
        last.content?.push(item)
      } else {
        content.push({ type: listType, attrs: kind.type === 'ordered' ? { start: kind.number } : undefined, content: [item] })
      }
    } else {
      content.push(paragraph)
    }
    previousNumber = kind.type === 'ordered' ? kind.number : undefined
  }
  return { type: 'doc', content }
}

const schema = getSchema(editorExtensions())

export function isSameContent(a: JSONContent, b: JSONContent): boolean {
  return Node.fromJSON(schema, a).eq(Node.fromJSON(schema, b))
}

const NAMED_COLORS: Record<string, string> = {
  black: '#000000', silver: '#c0c0c0', gray: '#808080', grey: '#808080', white: '#ffffff',
  maroon: '#800000', red: '#ff0000', purple: '#800080', fuchsia: '#ff00ff', magenta: '#ff00ff',
  green: '#008000', lime: '#00ff00', olive: '#808000', yellow: '#ffff00', navy: '#000080',
  blue: '#0000ff', teal: '#008080', aqua: '#00ffff', cyan: '#00ffff', orange: '#ffa500',
}

const hex2 = (value: number) => Math.round(Math.min(255, Math.max(0, value))).toString(16).padStart(2, '0')

/** A colour as the core's `#rrggbb`, or null for transparent or unrecognised colours. */
export function normalizeColor(color: string): string | null {
  const value = color.trim().toLowerCase()
  if (value in NAMED_COLORS) return NAMED_COLORS[value]
  const hex = /^#([0-9a-f]{3,8})$/.exec(value)?.[1]
  if (hex) {
    if (hex.length === 3 || hex.length === 4) {
      if (hex.length === 4 && hex[3] === '0') return null
      return `#${[...hex.slice(0, 3)].map((c) => c + c).join('')}`
    }
    if (hex.length === 6) return `#${hex}`
    if (hex.length === 8) return hex.slice(6) === '00' ? null : `#${hex.slice(0, 6)}`
    return null
  }
  const rgb = /^rgba?\(\s*([^)]*)\)$/.exec(value)?.[1]
  if (!rgb) return null
  const parts = rgb.split(/\s*[,/]\s*|\s+/).filter(Boolean)
  if (parts.length < 3 || parts.length > 4) return null
  const number = (part: string, scale: number) => {
    const match = /^(\d+(?:\.\d+)?|\.\d+)(%?)$/.exec(part)
    return match ? Number(match[1]) * (match[2] ? scale / 100 : 1) : NaN
  }
  const channels = parts.slice(0, 3).map((part) => number(part, 255))
  const alpha = parts[3] === undefined ? 1 : number(parts[3], 1)
  if ([...channels, alpha].some(Number.isNaN)) return null
  return alpha === 0 ? null : `#${channels.map(hex2).join('')}`
}

/** A font size as the core's `<n>pt`; pasted CSS pixels convert at 96 px per 72 pt. */
export function normalizeFontSize(size: string): string | null {
  const match = /^\s*(\d+(?:\.\d+)?|\.\d+)\s*(pt|px)?\s*$/i.exec(size)
  if (!match) return null
  const points = Number(match[1]) * (match[2]?.toLowerCase() === 'px' ? 0.75 : 1)
  return `${Math.round(points * 100) / 100}pt`
}

/** The first family in a CSS stack, as the core reads it (empty when there is none). */
function firstFamily(stack: string): string {
  const value = stack.trim()
  const quote = value[0] === '"' || value[0] === "'" ? value[0] : undefined
  const family = quote ? value.slice(1, value.indexOf(quote, 1) < 0 ? 1 : value.indexOf(quote, 1)) : value.split(',')[0]
  return family.trim()
}

/** Pasted rich text carries CSS the core refuses; keep what it accepts and drop the rest. */
function normalizeTextStyle(attrs: Record<string, unknown> | undefined): Record<string, unknown> {
  const result: Record<string, unknown> = { ...attrs }
  const normalizers: [string, (value: string) => string | null][] = [
    ['fontSize', normalizeFontSize],
    ['color', normalizeColor],
    ['fontFamily', (family) => firstFamily(family) ? family : null],
  ]
  for (const [key, normalize] of normalizers) {
    const value = result[key]
    if (typeof value !== 'string') continue
    const normalized = normalize(value)
    if (normalized === null) delete result[key]
    else result[key] = normalized
  }
  return result
}

function serializeInline(node: JSONContent, inHeading: boolean): JSONContent {
  const marks = (node.marks ?? []).map((mark) =>
    mark.type === 'textStyle' ? { ...mark, attrs: normalizeTextStyle(mark.attrs) } : mark)
  const attrs: Record<string, boolean> = {}
  for (const trait of inHeading ? ['italic'] : ['bold', 'italic']) {
    if (!marks.some((mark) => mark.type === trait)) attrs[trait] = false
  }
  const index = marks.findIndex((mark) => mark.type === 'textStyle')
  if (Object.keys(attrs).length > 0) {
    if (index === -1) marks.push({ type: 'textStyle', attrs })
    else marks[index] = { type: 'textStyle', attrs: { ...marks[index].attrs, ...attrs } }
  }
  return marks.length > 0 ? { ...node, marks } : node
}

/** The core lays out an outermost list and three nested levels. */
const MAX_LIST_LEVELS = 4

const isList = (node: JSONContent) => node.type === 'bulletList' || node.type === 'orderedList'

/**
 * One item per paragraph, with nested lists kept as nested lists up to the core's depth. A
 * multi-paragraph item becomes several items, and levels beyond the limit join the last one.
 */
function listItems(list: JSONContent, depth: number): JSONContent[] {
  const items: JSONContent[] = []
  for (const item of list.content ?? []) {
    for (const child of item.content ?? []) {
      if (isList(child)) {
        const previous = items.at(-1)
        if (previous?.content && depth + 1 < MAX_LIST_LEVELS) previous.content = [...previous.content, serializeList(child, depth + 1)]
        else items.push(...listItems(child, depth))
      } else if (child.type === 'paragraph' || child.type === 'heading') {
        const paragraph: JSONContent = { type: 'paragraph', content: child.content }
        if (child.attrs?.textAlign) paragraph.attrs = { textAlign: child.attrs.textAlign }
        items.push({ type: 'listItem', content: [serializeNode(paragraph, false)] })
      }
    }
  }
  return items
}

function serializeList(list: JSONContent, depth: number): JSONContent {
  const content = listItems(list, depth)
  return list.type === 'orderedList'
    ? { ...list, attrs: { start: list.attrs?.start ?? 1 }, content }
    : { ...list, content }
}

function serializeNode(node: JSONContent, inHeading: boolean): JSONContent {
  if (node.type === 'text' || node.type === 'hardBreak') return serializeInline(node, inHeading)
  if (isList(node)) return serializeList(node, 0)
  const content = node.content?.map((child) => serializeNode(child, inHeading || node.type === 'heading'))
  return content ? { ...node, content } : node
}

const isEmptyParagraph = (node: JSONContent) => node.type === 'paragraph' && !node.content?.length

/** Translate editor schema details to the core's ProseMirror input. */
export function toPdfEditorDoc(node: JSONContent): JSONContent {
  const doc = serializeNode(node, false)
  const content = [...doc.content ?? []]
  while (content.length > 1 && isEmptyParagraph(content[content.length - 1])) content.pop()
  return { ...doc, content }
}


export const BOX_DEFAULT_STYLE: TextRun['style'] = {
  family: 'Noto Sans', cssFamily: '"Noto Sans", sans-serif', sizePt: 12,
  bold: false, italic: false, underline: false, color: '#000000',
}

export function draftBlock(page: number, rect: RectPt, revision: number): TextBlock {
  return {
    id: -1, page, revision, rect, confidence: 1, editable: true, reasons: [], lineHeightPt: 14.4,
    content: { paragraphs: [{
      kind: { type: 'plain' }, align: 'left', runs: [{ text: '', style: { ...BOX_DEFAULT_STYLE } }],
    }] },
  }
}

export function hasVisibleText(content: JSONContent): boolean {
  return (content.type === 'text' && typeof content.text === 'string' && /\S/u.test(content.text))
    || (content.content?.some(hasVisibleText) ?? false)
}
