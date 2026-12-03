import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { DocInfo, PageObjectInfo } from '../api/types'
import ImageLayer from './ImageLayer'
import { listPageObjects, replaceImage, reviseImage, reviseForeignObject } from '../api/ipc'

vi.mock('../api/ipc', () => ({ listPageObjects: vi.fn(), reviseForeignObject: vi.fn(), reviseImage: vi.fn(), replaceImage: vi.fn(), placeImage: vi.fn() }))

const doc = { id: 1, revision: 4, pages: [{ widthPt: 600, heightPt: 800 }] } as unknown as DocInfo
const images: PageObjectInfo[] = [{ id: 'abcdef0123456789', kind: "image", ours: true, editable: true, reason: null, rect: { x: 100, y: 200, w: 200, h: 100 } }]
const apply = vi.fn(async (edit: () => Promise<DocInfo>) => edit())

beforeEach(() => {
  vi.stubGlobal('PointerEvent', MouseEvent)
  vi.mocked(listPageObjects).mockResolvedValue(images)
  vi.mocked(reviseImage).mockResolvedValue(doc)
  vi.mocked(replaceImage).mockResolvedValue(doc)
  apply.mockClear()
  apply.mockImplementation(async (edit) => edit())
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.clearAllMocks() })

function layer(d: DocInfo = doc) {
  return <ImageLayer doc={d} page={0} scale={1} applyEdit={apply as never} />
}

async function choose() {
  fireEvent.click(await screen.findByRole('button', { name: 'Image' }))
}

test('the page\'s images appear as outlines and choosing one shows its handles', async () => {
  render(layer())
  const outline = await screen.findByRole('button', { name: 'Image' })
  expect(outline).toHaveStyle({ left: '100px', top: '200px', width: '200px', height: '100px' })
  expect(screen.queryByRole('group', { name: 'Image handles' })).toBeNull()
  fireEvent.click(outline)
  expect(screen.getByRole('group', { name: 'Image handles' })).toBeInTheDocument()
})

test('releasing a drag sends one revise with the new rect', async () => {
  render(layer())
  await choose()
  const grip = screen.getByRole('separator', { name: 'Move image' })
  grip.setPointerCapture = vi.fn()
  grip.releasePointerCapture = vi.fn()
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 170, clientY: 180, pointerId: 1 })
  fireEvent.pointerUp(grip, { clientX: 170, clientY: 180, pointerId: 1 })
  await waitFor(() => expect(reviseImage).toHaveBeenCalledTimes(1))
  expect(reviseImage).toHaveBeenCalledWith(1, 0, 4, 'abcdef0123456789', { x: 120, y: 190, w: 200, h: 100 })
  expect(apply).toHaveBeenCalledTimes(1)
})

test('Replace sends the new file\'s bytes once', async () => {
  const { container } = render(layer())
  await choose()
  const input = container.querySelector('input[type="file"]') as HTMLInputElement
  await userEvent.upload(input, new File([new Uint8Array([137, 80, 78, 71])], 'b.png', { type: 'image/png' }))
  await waitFor(() => expect(replaceImage).toHaveBeenCalledTimes(1))
  expect(replaceImage).toHaveBeenCalledWith(1, 0, 4, 'abcdef0123456789', expect.any(Uint8Array))
})

test('Delete sends a revise without a rect, by button and by key', async () => {
  render(layer())
  await choose()
  await userEvent.click(screen.getByRole('button', { name: 'Delete image' }))
  await waitFor(() => expect(reviseImage).toHaveBeenLastCalledWith(1, 0, 4, 'abcdef0123456789', null))
  cleanup()
  render(layer())
  await choose()
  fireEvent.keyDown(window, { key: 'Delete' })
  await waitFor(() => expect(reviseImage).toHaveBeenCalledTimes(2))
})

test('a failed edit puts the handles back on the image', async () => {
  apply.mockImplementation((async () => null) as never)
  render(layer())
  await choose()
  const grip = screen.getByRole('separator', { name: 'Move image' })
  grip.setPointerCapture = vi.fn()
  grip.releasePointerCapture = vi.fn()
  fireEvent.pointerDown(grip, { clientX: 150, clientY: 190, button: 0, pointerId: 1 })
  fireEvent.pointerMove(grip, { clientX: 250, clientY: 190, pointerId: 1 })
  fireEvent.pointerUp(grip, { clientX: 250, clientY: 190, pointerId: 1 })
  await waitFor(() => expect(apply).toHaveBeenCalledTimes(1))
  await waitFor(() => expect(screen.getByRole('group', { name: 'Image handles' })).toHaveStyle({ left: '100px' }))
})

test('the choice survives a new revision, and Escape clears it', async () => {
  const view = render(layer())
  await choose()
  view.rerender(layer({ ...doc, revision: 5 }))
  await waitFor(() => expect(listPageObjects).toHaveBeenLastCalledWith(1, 0, 5))
  expect(screen.getByRole('group', { name: 'Image handles' })).toBeInTheDocument()
  fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.queryByRole('group', { name: 'Image handles' })).toBeNull()
})

test('a second edit is not sent while the first is still running', async () => {
  let finish: (info: DocInfo) => void = () => {}
  apply.mockImplementation(() => new Promise<DocInfo>((resolve) => { finish = resolve }))
  render(layer())
  await choose()
  await userEvent.click(screen.getByRole('button', { name: 'Delete image' }))
  await waitFor(() => expect(apply).toHaveBeenCalledTimes(1))
  fireEvent.keyDown(window, { key: 'Delete' })
  expect(apply).toHaveBeenCalledTimes(1)
  finish(doc)
})

test('a replacement file over 25 MB is refused with a message through the edit path', async () => {
  const errors: unknown[] = []
  apply.mockImplementation((async (edit: () => Promise<DocInfo>) => {
    try { return await edit() } catch (error) { errors.push(error); return null }
  }) as never)
  const { container } = render(layer())
  await choose()
  const big = new File([new Uint8Array(4)], 'big.png', { type: 'image/png' })
  Object.defineProperty(big, 'size', { value: 25 * 1024 * 1024 + 1 })
  await userEvent.upload(container.querySelector('input[type="file"]') as HTMLInputElement, big)
  await waitFor(() => expect(errors).toHaveLength(1))
  expect(errors[0]).toMatchObject({ kind: 'InvalidRequest', message: expect.stringMatching(/25 MB/) })
  expect(replaceImage).not.toHaveBeenCalled()
})

test('a foreign path exposes only move and delete, and selection expires on a new revision', async () => {
  vi.mocked(listPageObjects).mockResolvedValue([{
    id: 'foreign:2', kind: 'path', ours: false, editable: true, reason: null, rect: images[0].rect,
  }])
  const view = render(layer())
  fireEvent.click(await screen.findByRole('button', { name: 'Existing path' }))
  const grip = screen.getByRole('separator', { name: 'Move path' })
  expect(screen.queryByRole('button', { name: 'Replace image' })).not.toBeInTheDocument()
  expect(screen.queryByRole('separator', { name: /Resize width/ })).not.toBeInTheDocument()
  fireEvent.keyDown(grip, { key: 'ArrowRight' })
  await waitFor(() => expect(reviseForeignObject).toHaveBeenCalledWith(1, 0, 4, 'foreign:2', { kind: 'move', dx: 1, dy: 0 }))
  view.rerender(layer({ ...doc, revision: 5 }))
  await screen.findByRole('button', { name: 'Existing path' })
  expect(screen.queryByRole('group', { name: 'Path handles' })).not.toBeInTheDocument()
})

test('a clipped foreign object shows its reason without write actions', async () => {
  vi.mocked(listPageObjects).mockResolvedValue([{
    id: 'foreign:2', kind: 'image', ours: false, editable: false, reason: 'Clipped', rect: images[0].rect,
  }])
  render(layer())
  fireEvent.click(await screen.findByRole('button', { name: 'Existing image' }))
  expect(screen.getByText('Clipped')).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Delete image' })).not.toBeInTheDocument()
  fireEvent.keyDown(window, { key: 'Delete' })
  expect(reviseForeignObject).not.toHaveBeenCalled()
})
