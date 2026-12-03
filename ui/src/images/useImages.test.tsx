import { act, cleanup, render, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { DocInfo } from '../api/types'
import { useImages } from './useImages'
import { listPageImages, placeImage } from '../api/ipc'

vi.mock('../api/ipc', () => ({ placeImage: vi.fn(), listPageImages: vi.fn(), reviseImage: vi.fn(), replaceImage: vi.fn() }))

const doc = { id: 1, revision: 4, pages: [{ widthPt: 600, heightPt: 800 }] } as unknown as DocInfo
const apply = vi.fn(async (edit: () => Promise<DocInfo>) => edit())
const report = vi.fn()

beforeEach(() => {
  vi.stubGlobal('PointerEvent', MouseEvent)
  vi.stubGlobal('createImageBitmap', vi.fn(async () => ({ width: 200, height: 100, close: vi.fn() })))
  vi.mocked(placeImage).mockResolvedValue({ info: doc, notices: [] } as never)
  vi.mocked(listPageImages).mockResolvedValue([])
  apply.mockClear()
  report.mockClear()
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.clearAllMocks() })

const file = (size = 8) => new File([new Uint8Array(size)], 'a.png', { type: 'image/png' })

test('choosing a file starts placement and clicking the page adds the image once', async () => {
  const { result } = renderHook(() => useImages(doc, true, apply as never, report))
  expect(result.current.active).toBe(false)
  await act(async () => { await result.current.chooseFile(file()) })
  expect(result.current.active).toBe(true)
  const { container } = render(<>{result.current.render(0, 2)}</>)
  const surface = container.querySelector('.image-placement')!
  const { fireEvent } = await import('@testing-library/react')
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 200, clientY: 300 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 200, clientY: 300 })
  await waitFor(() => expect(placeImage).toHaveBeenCalledTimes(1))
  expect(placeImage).toHaveBeenCalledWith(1, 0, 4, { x: 100, y: 150, w: 200, h: 100 }, expect.any(Uint8Array))
  expect(apply).toHaveBeenCalledTimes(1)
  await waitFor(() => expect(result.current.active).toBe(false))
})

test('a file over 25 MB or one the browser cannot read reports a message and starts nothing', async () => {
  const { result } = renderHook(() => useImages(doc, true, apply as never, report))
  const big = file(1)
  Object.defineProperty(big, 'size', { value: 25 * 1024 * 1024 + 1 })
  await act(async () => { await result.current.chooseFile(big) })
  expect(report).toHaveBeenLastCalledWith(expect.stringMatching(/25 MB/))
  vi.stubGlobal('createImageBitmap', vi.fn(async () => { throw new Error('bad') }))
  await act(async () => { await result.current.chooseFile(file()) })
  expect(report).toHaveBeenLastCalledWith(expect.stringMatching(/could not be read/i))
  expect(result.current.active).toBe(false)
})

test('nothing starts while the editor is off, and cancel ends placement', async () => {
  const { result, rerender } = renderHook(({ enabled }) => useImages(doc, enabled, apply as never, report), { initialProps: { enabled: false } })
  await act(async () => { await result.current.chooseFile(file()) })
  expect(result.current.active).toBe(false)
  rerender({ enabled: true })
  await act(async () => { await result.current.chooseFile(file()) })
  expect(result.current.active).toBe(true)
  act(() => result.current.cancel())
  expect(result.current.active).toBe(false)
})
