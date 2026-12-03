import { act, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { DropHandlers } from '../api/events'
import type { DropState } from './decideDrop'
import { useFileDrop } from './useFileDrop'

const bus = vi.hoisted(() => ({ h: null as DropHandlers | null, stop: vi.fn() }))
vi.mock('../api/events', () => ({
  listenDrop: async (h: DropHandlers) => {
    bus.h = h
    return bus.stop
  },
}))

const idle: DropState = { hasDoc: false, textMode: false, blockOpen: false, editBusy: false, modalOpen: false }
const realHitTest = document.elementFromPoint

function setup(state: DropState) {
  const s = { current: state }
  const opts = {
    state: () => s.current,
    onOpen: vi.fn(),
    onAsk: vi.fn(),
    onInsert: vi.fn(),
    onBanner: vi.fn(),
    onDropStart: vi.fn(),
  }
  const hook = renderHook(() => useFileDrop(opts))
  return { s, opts, hook }
}
const files = (paths: string[], rejected = 0) => ({ paths, rejected, tooMany: false, x: 5, y: 7 })

beforeEach(() => {
  bus.h = null
  bus.stop.mockReset()
})
afterEach(() => {
  document.elementFromPoint = realHitTest
})

test('a drop is forwarded by the decision taken at drop time', async () => {
  const { s, opts } = setup(idle)
  await waitFor(() => expect(bus.h).not.toBeNull())
  act(() => bus.h!.drop(files(['/a.pdf', '/b.pdf'])))
  expect(opts.onOpen).toHaveBeenCalledWith(['/a.pdf', '/b.pdf'])
  expect(opts.onDropStart).toHaveBeenCalledTimes(1)
  expect(opts.onBanner).not.toHaveBeenCalled()

  s.current = { ...idle, hasDoc: true }
  act(() => bus.h!.drop(files(['/a.pdf'])))
  expect(opts.onAsk).toHaveBeenCalledWith(['/a.pdf'])
})

test('an insert drop passes the strip index under the drop point, or null off the strip', async () => {
  const { opts } = setup({ ...idle, hasDoc: true, textMode: true })
  await waitFor(() => expect(bus.h).not.toBeNull())
  const nav = document.createElement('nav')
  nav.className = 'thumbnails'
  nav.setAttribute('data-count', '4')
  document.body.append(nav)
  const hit = vi.fn((): Element | null => nav)
  document.elementFromPoint = hit
  act(() => bus.h!.drop(files(['/a.pdf'])))
  expect(hit).toHaveBeenCalledWith(5, 7)
  expect(opts.onInsert).toHaveBeenLastCalledWith(['/a.pdf'], 4)
  hit.mockReturnValue(document.body)
  act(() => bus.h!.drop(files(['/a.pdf'])))
  expect(opts.onInsert).toHaveBeenLastCalledWith(['/a.pdf'], null)
  nav.remove()
})

test('a partly rejected drop shows the banner and still forwards the PDFs', async () => {
  const { opts } = setup(idle)
  await waitFor(() => expect(bus.h).not.toBeNull())
  act(() => bus.h!.drop(files(['/a.pdf'], 2)))
  expect(opts.onBanner).toHaveBeenCalledWith('Items that are not PDF files were ignored.')
  expect(opts.onOpen).toHaveBeenCalledWith(['/a.pdf'])
})

test('a refused or empty drop forwards nothing', async () => {
  const { s, opts } = setup({ ...idle, modalOpen: true })
  await waitFor(() => expect(bus.h).not.toBeNull())
  act(() => bus.h!.drop(files(['/a.pdf'])))
  s.current = { ...idle, editBusy: true }
  act(() => bus.h!.drop(files(['/a.pdf'])))
  s.current = { ...idle, hasDoc: true, textMode: true, blockOpen: true }
  act(() => bus.h!.drop(files(['/a.pdf'])))
  s.current = idle
  act(() => bus.h!.drop(files([], 3)))
  act(() => bus.h!.drop({ ...files([]), tooMany: true }))
  expect(opts.onBanner.mock.calls.map(([m]) => m)).toEqual([
    'Close the open dialog, then drop the file again.',
    'An edit is still being applied — drop the file again in a moment.',
    'Finish or cancel the text edit, then drop the file again.',
    'Only PDF files can be dropped.',
    'Drop at most 10 files at a time.',
  ])
  for (const f of [opts.onOpen, opts.onAsk, opts.onInsert]) expect(f).not.toHaveBeenCalled()
})

test('over before any enter shows nothing, and unmount stops listening', async () => {
  const { hook } = setup(idle)
  await waitFor(() => expect(bus.h).not.toBeNull())
  act(() => bus.h!.over({ x: 1, y: 1 }))
  expect(hook.result.current).toEqual({ overlay: null, stripBefore: null })
  act(() => bus.h!.enter({ pdfCount: 1, tooMany: false, x: 1, y: 1 }))
  expect(hook.result.current.overlay).toBe('Drop PDF to open')
  hook.unmount()
  expect(bus.stop).toHaveBeenCalled()
})
