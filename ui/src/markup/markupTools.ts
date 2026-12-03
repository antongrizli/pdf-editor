import type { MarkupKind, ShapeKind } from '../api/types'

export type Rgb = [number, number, number]
/** The active annotation tool: a text-markup style, a mark to add, selecting existing annotations, or none. */
export type MarkupTool = MarkupKind | 'select' | 'note' | 'freetext' | 'ink' | ShapeKind | null
/** Tools that draw in a colour the user can pick. */
export type ColorTool = MarkupKind | 'note' | 'freetext' | 'ink' | ShapeKind

/** Default colour of each tool (yellow highlight and note, red strikethrough and ink, black underline and text). */
export const MARKUP_COLORS: Record<ColorTool, Rgb> = {
  highlight: [255, 235, 0],
  strikeout: [220, 0, 0],
  underline: [0, 0, 0],
  note: [255, 235, 0],
  freetext: [0, 0, 0],
  ink: [220, 0, 0],
  line: [0, 0, 0],
  arrow: [0, 0, 0],
  rectangle: [0, 0, 0],
  ellipse: [0, 0, 0],
}

export const PALETTE: { name: string; rgb: Rgb }[] = [
  { name: 'Yellow', rgb: [255, 235, 0] },
  { name: 'Green', rgb: [120, 230, 100] },
  { name: 'Pink', rgb: [255, 140, 200] },
  { name: 'Blue', rgb: [120, 200, 255] },
  { name: 'Red', rgb: [220, 0, 0] },
  { name: 'Black', rgb: [0, 0, 0] },
]

/** A tool that has a colour. */
export function hasColor(tool: MarkupTool): tool is ColorTool {
  return tool !== null && tool !== 'select'
}

/** A highlight, underline or strikethrough: a drag over text. */
export function isTextMarkup(tool: MarkupTool): tool is MarkupKind {
  return tool === 'highlight' || tool === 'underline' || tool === 'strikeout'
}

/** Smallest free-text box a drag may create, in points. */
export const MIN_FREE_TEXT = { w: 24, h: 16 }
export const FREE_TEXT_SIZE = 12
export const INK_WIDTH = 2
export const MAX_TEXT_CHARS = 10_000

export function isShape(tool: MarkupTool): tool is ShapeKind {
  return tool === 'line' || tool === 'arrow' || isClosedShape(tool)
}

export function isClosedShape(tool: MarkupTool): tool is 'rectangle' | 'ellipse' {
  return tool === 'rectangle' || tool === 'ellipse'
}
