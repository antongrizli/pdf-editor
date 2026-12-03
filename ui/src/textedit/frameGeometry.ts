import type { RectPt } from '../api/types'

export type Handle = 'move' | 'left' | 'right' | 'bottom'

export const MIN_FRAME_WIDTH_PT = 24
export const SNAP_PT = 6
const PAGE_MARGIN_PT = 36

interface Page { widthPt: number; heightPt: number }
interface Delta { x: number; y: number }

const clamp = (value: number, low: number, high: number) => Math.min(Math.max(value, low), Math.max(low, high))
const finite = (value: number, fallback: number) => (Number.isFinite(value) ? value : fallback)
const snapTo = (value: number, target: number, distance: number) =>
  distance > 0 && Math.abs(value - target) <= distance ? target : value

/** Keeps a frame on the page, at least one glyph wide and one line high. */
export function clampFrame(frame: RectPt, page: Page, minLinePt: number, minWidthPt = MIN_FRAME_WIDTH_PT): RectPt {
  const w = clamp(finite(frame.w, minWidthPt), Math.min(minWidthPt, page.widthPt), page.widthPt)
  const h = clamp(finite(frame.h, minLinePt), Math.min(minLinePt, page.heightPt), page.heightPt)
  return {
    x: clamp(finite(frame.x, 0), 0, page.widthPt - w),
    y: clamp(finite(frame.y, 0), 0, page.heightPt - h),
    w,
    h,
  }
}

/** The frame after dragging `handle` by `delta` points from `start`; edges snap to page margins. */
export function dragFrame(
  start: RectPt, handle: Handle, delta: Delta, page: Page, minLinePt: number, snapPt = SNAP_PT, minWidthPt = MIN_FRAME_WIDTH_PT,
): RectPt {
  if (!Number.isFinite(delta.x) || !Number.isFinite(delta.y)) return start
  const base = clampFrame(start, page, minLinePt, minWidthPt)
  const rightLimit = page.widthPt - PAGE_MARGIN_PT
  const bottomLimit = page.heightPt - PAGE_MARGIN_PT
  switch (handle) {
    case 'move': {
      let x = base.x + delta.x
      let y = base.y + delta.y
      x = snapTo(x, PAGE_MARGIN_PT, snapPt)
      x = snapTo(x + base.w, rightLimit, snapPt) - base.w
      y = snapTo(y, PAGE_MARGIN_PT, snapPt)
      y = snapTo(y + base.h, bottomLimit, snapPt) - base.h
      return { ...base, x: clamp(x, 0, page.widthPt - base.w), y: clamp(y, 0, page.heightPt - base.h) }
    }
    case 'left': {
      const right = base.x + base.w
      const x = clamp(snapTo(base.x + delta.x, PAGE_MARGIN_PT, snapPt), 0, right - minWidthPt)
      return { ...base, x, w: right - x }
    }
    case 'right': {
      const right = snapTo(base.x + base.w + delta.x, rightLimit, snapPt)
      return { ...base, w: clamp(right - base.x, minWidthPt, page.widthPt - base.x) }
    }
    case 'bottom': {
      const bottom = snapTo(base.y + base.h + delta.y, bottomLimit, snapPt)
      return { ...base, h: clamp(bottom - base.y, minLinePt, page.heightPt - base.y) }
    }
  }
}

/** Moves a frame by whole points (keyboard nudging); never snaps. */
export function nudgeFrame(frame: RectPt, dx: number, dy: number, page: Page, minLinePt: number): RectPt {
  return dragFrame(frame, 'move', { x: dx, y: dy }, page, minLinePt, 0)
}

/** Resizes an image while keeping its aspect ratio, with the opposite edge anchored. */
export function dragImageFrame(start: RectPt, handle: Handle, delta: Delta, page: Page, ratio: number): RectPt {
  if (handle === 'move') {
    return {
      ...start,
      x: clamp(start.x + delta.x, 0, page.widthPt - start.w),
      y: clamp(start.y + delta.y, 0, page.heightPt - start.h),
    }
  }
  const anchoredRight = start.x + start.w
  const room = handle === 'left' ? anchoredRight : page.widthPt - start.x
  const maxWidth = Math.min(room, (page.heightPt - start.y) * ratio)
  const change = handle === 'bottom' ? delta.y * ratio : handle === 'left' ? -delta.x : delta.x
  const w = clamp(start.w + change, Math.min(maxWidth, Math.max(8, ratio, 8 * ratio)), maxWidth)
  return { x: handle === 'left' ? anchoredRight - w : start.x, y: start.y, w, h: w / ratio }
}
