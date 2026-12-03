import type { RectPt } from '../api/types'

export const CLICK_BOX_WIDTH_PT = 240
export const MIN_BOX_WIDTH_PT = 24
export const MIN_BOX_HEIGHT_PT = 14.4
export const DRAG_THRESHOLD_CSS = 4

interface Point { x: number; y: number }
interface Page { widthPt: number; heightPt: number }

export function boxFromPointer(start: Point, end: Point, scale: number, page: Page): RectPt {
  if (![scale, page.widthPt, page.heightPt].every(value => Number.isFinite(value) && value > 0)
    || ![start.x, start.y, end.x, end.y].every(Number.isFinite)) {
    throw new RangeError('A text box needs finite points and positive page dimensions and scale.')
  }
  const clamp = (value: number, limit: number) => Math.max(0, Math.min(value / scale, limit))
  const from = { x: clamp(start.x, page.widthPt), y: clamp(start.y, page.heightPt) }
  const to = { x: clamp(end.x, page.widthPt), y: clamp(end.y, page.heightPt) }
  const click = Math.abs(end.x - start.x) < DRAG_THRESHOLD_CSS
    && Math.abs(end.y - start.y) < DRAG_THRESHOLD_CSS
  const w = Math.min(page.widthPt, click ? CLICK_BOX_WIDTH_PT : Math.max(MIN_BOX_WIDTH_PT, Math.abs(to.x - from.x)))
  const h = Math.min(page.heightPt, click ? MIN_BOX_HEIGHT_PT : Math.max(MIN_BOX_HEIGHT_PT, Math.abs(to.y - from.y)))
  return {
    x: Math.min(click ? from.x : Math.min(from.x, to.x), page.widthPt - w),
    y: Math.min(click ? from.y : Math.min(from.y, to.y), page.heightPt - h),
    w,
    h,
  }
}
