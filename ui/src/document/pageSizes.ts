export type PresetId = 'a4' | 'letter' | 'legal' | 'a5'
export const PAGE_PRESETS: Record<PresetId, { label: string; widthPt: number; heightPt: number }> = {
  a4: { label: 'A4 (210 × 297 mm)', widthPt: 595.28, heightPt: 841.89 },
  letter: { label: 'Letter (8.5 × 11 in)', widthPt: 612, heightPt: 792 },
  legal: { label: 'Legal (8.5 × 14 in)', widthPt: 612, heightPt: 1008 },
  a5: { label: 'A5 (148 × 210 mm)', widthPt: 419.53, heightPt: 595.28 },
}
export const MIN_PAGE_PT = 3
export const MAX_PAGE_PT = 14400
export const MAX_NEW_PAGES = 500
export const SIZE_ERROR = 'Each side must be between 3 and 14400 points (about 1.1–5080 mm or 0.05–200 in).'
export const PAGES_ERROR = 'Enter a whole number of pages from 1 to 500.'

export interface NewDocumentRequest {
  widthPt: number
  heightPt: number
  pages: number
}

export function toPoints(value: number, unit: 'mm' | 'in'): number {
  return unit === 'mm' ? value * 72 / 25.4 : value * 72
}

export function resolveNewDocument(input: {
  size: PresetId | 'custom'
  customWidth: string
  customHeight: string
  unit: 'mm' | 'in'
  orientation: 'portrait' | 'landscape'
  pages: string
}): NewDocumentRequest | { error: string } {
  const pages = Number(input.pages)
  if (!Number.isInteger(pages) || pages < 1 || pages > MAX_NEW_PAGES) return { error: PAGES_ERROR }
  const dimensions = input.size === 'custom'
    ? { widthPt: toPoints(Number(input.customWidth), input.unit), heightPt: toPoints(Number(input.customHeight), input.unit) }
    : PAGE_PRESETS[input.size]
  const sides = [dimensions.widthPt, dimensions.heightPt]
  if (sides.some(side => !Number.isFinite(side) || side < MIN_PAGE_PT || side > MAX_PAGE_PT)) {
    return { error: SIZE_ERROR }
  }
  const short = Math.min(...sides)
  const long = Math.max(...sides)
  return input.orientation === 'landscape'
    ? { widthPt: long, heightPt: short, pages }
    : { widthPt: short, heightPt: long, pages }
}
