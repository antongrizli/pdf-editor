import type { Editor } from '@tiptap/core'
import { firstFamily, fontStack } from './fontStack'

export type StyleAlign = 'left' | 'center' | 'right' | 'justify'

/** A named look for a text area: one family, size, colour, emphasis and alignment. */
export interface StylePreset {
  id: string
  name: string
  family: string
  sizePt: number
  bold: boolean
  italic: boolean
  color: string
  align: StyleAlign
}

/** Presets live in the webview's storage, shared by every window; they are never put in a PDF. */
export const STYLES_KEY = 'pdf-editor.textStyles'

const ALIGNS: readonly StyleAlign[] = ['left', 'center', 'right', 'justify']

function valid(value: unknown): value is StylePreset {
  if (typeof value !== 'object' || value === null) return false
  const p = value as Record<string, unknown>
  return typeof p.id === 'string' && p.id !== ''
    && typeof p.name === 'string' && p.name.trim() !== ''
    && typeof p.family === 'string' && p.family.trim() !== ''
    && typeof p.sizePt === 'number' && Number.isFinite(p.sizePt) && p.sizePt >= 1 && p.sizePt <= 500
    && typeof p.bold === 'boolean' && typeof p.italic === 'boolean'
    && typeof p.color === 'string' && /^#[\da-f]{6}$/i.test(p.color)
    && ALIGNS.includes(p.align as StyleAlign)
}

/** Invalid entries are dropped; text that is not a list of presets at all is `corrupt`. */
export function parsePresets(text: string): { presets: StylePreset[]; corrupt: boolean } {
  let data: unknown
  try {
    data = JSON.parse(text)
  } catch {
    return { presets: [], corrupt: true }
  }
  if (!Array.isArray(data)) return { presets: [], corrupt: true }
  return { presets: data.filter(valid), corrupt: false }
}

export function loadPresets(): { presets: StylePreset[]; corrupt: boolean } {
  try {
    const text = localStorage.getItem(STYLES_KEY)
    return text === null ? { presets: [], corrupt: false } : parsePresets(text)
  } catch {
    return { presets: [], corrupt: false } // storage unavailable: presets last for the session only
  }
}

export function savePresets(presets: StylePreset[]): void {
  try {
    localStorage.setItem(STYLES_KEY, JSON.stringify(presets))
  } catch {
    // Storage is optional.
  }
}

/** Restyles all of the editor's text, as one undo step in the editor. */
export function applyPreset(editor: Editor, preset: StylePreset): void {
  const chain = editor.chain().selectAll()
    .setFontFamily(fontStack(preset.family))
    .setFontSize(`${preset.sizePt}pt`)
    .setColor(preset.color)
    .setTextAlign(preset.align)
  if (preset.bold) chain.setBold()
  else chain.unsetBold()
  if (preset.italic) chain.setItalic()
  else chain.unsetItalic()
  chain.run()
}

/** A preset from the formatting at the editor's selection. */
export function presetFromEditor(editor: Editor, name: string, id: string): StylePreset {
  const attributes = editor.getAttributes('textStyle')
  const size = typeof attributes.fontSize === 'string' ? Number.parseFloat(attributes.fontSize) : Number.NaN
  const color = typeof attributes.color === 'string' && /^#[\da-f]{6}$/i.test(attributes.color) ? attributes.color : '#000000'
  return {
    id,
    name: name.trim(),
    family: firstFamily(attributes.fontFamily) || 'Noto Sans',
    sizePt: Number.isFinite(size) && size >= 1 && size <= 500 ? size : 12,
    bold: editor.isActive('bold'),
    italic: editor.isActive('italic'),
    color,
    align: ALIGNS.find((textAlign) => editor.isActive({ textAlign })) ?? 'left',
  }
}

type Snapshot = { presets: StylePreset[]; corrupt: boolean }

let snapshot: Snapshot = loadPresets()
const listeners = new Set<() => void>()
const emit = () => listeners.forEach((listener) => listener())

/** One shared list for every toolbar copy and window; changes are saved at once. */
export const stylesStore = {
  get: (): Snapshot => snapshot,
  subscribe(listener: () => void) {
    listeners.add(listener)
    return () => { listeners.delete(listener) }
  },
  add(preset: StylePreset) {
    snapshot = { presets: [...snapshot.presets, preset], corrupt: false }
    savePresets(snapshot.presets)
    emit()
  },
  remove(id: string) {
    snapshot = { presets: snapshot.presets.filter((preset) => preset.id !== id), corrupt: snapshot.corrupt }
    savePresets(snapshot.presets)
    emit()
  },
  /** Re-reads storage, for another window's change. */
  reload() {
    snapshot = loadPresets()
    emit()
  },
}

if (typeof window !== 'undefined') {
  window.addEventListener('storage', (event) => {
    if (event.key === STYLES_KEY || event.key === null) stylesStore.reload()
  })
}
