import { describe, expect, test } from 'vitest'
import { clampFrame, dragFrame, MIN_FRAME_WIDTH_PT, nudgeFrame, SNAP_PT } from './frameGeometry'

const page = { widthPt: 600, heightPt: 800 }
const line = 14
const start = { x: 100, y: 200, w: 200, h: 60 }

describe('dragFrame', () => {
  test('move keeps size and clamps inside the page on all sides', () => {
    expect(dragFrame(start, 'move', { x: 30, y: -20 }, page, line, 0)).toEqual({ x: 130, y: 180, w: 200, h: 60 })
    expect(dragFrame(start, 'move', { x: -500, y: -500 }, page, line, 0)).toEqual({ x: 0, y: 0, w: 200, h: 60 })
    expect(dragFrame(start, 'move', { x: 900, y: 900 }, page, line, 0)).toEqual({ x: 400, y: 740, w: 200, h: 60 })
  })

  test('left keeps the right edge fixed', () => {
    expect(dragFrame(start, 'left', { x: -40, y: 99 }, page, line, 0)).toEqual({ x: 60, y: 200, w: 240, h: 60 })
    expect(dragFrame(start, 'left', { x: 20, y: 0 }, page, line, 0)).toEqual({ x: 120, y: 200, w: 180, h: 60 })
  })

  test('left stops at the minimum width instead of crossing the right edge', () => {
    const frame = dragFrame(start, 'left', { x: 500, y: 0 }, page, line, 0)
    expect(frame.w).toBe(MIN_FRAME_WIDTH_PT)
    expect(frame.x + frame.w).toBe(300)
  })

  test('right changes only the width and stays on the page', () => {
    expect(dragFrame(start, 'right', { x: 50, y: 70 }, page, line, 0)).toEqual({ x: 100, y: 200, w: 250, h: 60 })
    expect(dragFrame(start, 'right', { x: 900, y: 0 }, page, line, 0).w).toBe(500)
    expect(dragFrame(start, 'right', { x: -900, y: 0 }, page, line, 0).w).toBe(MIN_FRAME_WIDTH_PT)
  })

  test('bottom changes only the height, never below one line', () => {
    expect(dragFrame(start, 'bottom', { x: 70, y: 40 }, page, line, 0)).toEqual({ x: 100, y: 200, w: 200, h: 100 })
    expect(dragFrame(start, 'bottom', { x: 0, y: -900 }, page, line, 0).h).toBe(line)
    expect(dragFrame(start, 'bottom', { x: 0, y: 900 }, page, line, 0).h).toBe(600)
  })

  test('an edge within the snap distance of a page margin snaps to it', () => {
    expect(dragFrame({ ...start, x: 60 }, 'move', { x: -20, y: 0 }, page, line).x).toBe(36)
    expect(dragFrame(start, 'right', { x: 600 - 36 - 300 + 4, y: 0 }, page, line).w).toBe(600 - 36 - 100)
    expect(dragFrame(start, 'move', { x: 10, y: 0 }, page, line).x).toBe(110)
    expect(SNAP_PT).toBe(6)
  })

  test('non-finite input returns the start frame', () => {
    expect(dragFrame(start, 'move', { x: Number.NaN, y: 0 }, page, line)).toEqual(start)
    expect(dragFrame(start, 'right', { x: Infinity, y: 0 }, page, line)).toEqual(start)
  })
})

describe('nudgeFrame', () => {
  test('moves by exactly the requested points, clamped, with no snapping', () => {
    expect(nudgeFrame({ ...start, x: 40 }, -1, 0, page, line).x).toBe(39)
    expect(nudgeFrame(start, 0, 10, page, line).y).toBe(210)
    expect(nudgeFrame({ ...start, x: 0 }, -1, 0, page, line).x).toBe(0)
  })
})

describe('clampFrame', () => {
  test('enforces minimums and keeps the frame on the page', () => {
    expect(clampFrame({ x: 590, y: 790, w: 2, h: 1 }, page, line)).toEqual({ x: 576, y: 786, w: 24, h: 14 })
    expect(clampFrame({ x: -5, y: -5, w: 9999, h: 9999 }, page, line)).toEqual({ x: 0, y: 0, w: 600, h: 800 })
    expect(clampFrame({ x: Number.NaN, y: 0, w: 50, h: 20 }, page, line).x).toBe(0)
  })
})

test('small shapes retain their dimensions on move', () => {
  const small = { x: 100, y: 100, w: 5, h: 3 }
  expect(dragFrame(small, 'move', { x: 1, y: 2 }, page, 0.5, 0, 0.5))
    .toEqual({ x: 101, y: 102, w: 5, h: 3 })
})
