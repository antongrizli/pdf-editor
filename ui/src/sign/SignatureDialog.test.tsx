import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { Signature } from '../api/types'
import SignatureDialog from './SignatureDialog'

const saved: Signature = { id: 'ink', name: 'Signature', kind: 'drawn', png: [137, 80], widthPx: 10, heightPx: 10 }
const canvas = {
  beginPath: vi.fn(), arc: vi.fn(), fill: vi.fn(), moveTo: vi.fn(), lineTo: vi.fn(),
  quadraticCurveTo: vi.fn(), stroke: vi.fn(), drawImage: vi.fn(),
  fillText: vi.fn(), getImageData: vi.fn(() => ({ data: new Uint8ClampedArray([0, 0, 0, 255]) })),
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(canvas as unknown as CanvasRenderingContext2D)
  vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation((callback) => callback(new Blob([new Uint8Array([137, 80])])))
  Object.defineProperty(document, 'fonts', { configurable: true, value: { load: vi.fn(async () => []) } })
})
afterEach(() => {
  cleanup()
  Reflect.deleteProperty(document, 'fonts')
  vi.restoreAllMocks()
  vi.clearAllMocks()
})

test('an empty pad cannot be used and a stroke produces a signature', async () => {
  const onSave = vi.fn(async () => saved)
  const onUse = vi.fn()
  render(<SignatureDialog onSave={onSave} onUse={onUse} onClose={() => {}} />)
  const apply = screen.getByRole('button', { name: 'Use signature' })
  expect(apply).toBeDisabled()
  const pad = screen.getByLabelText('Draw your signature')
  fireEvent.pointerDown(pad, { button: 0, pointerId: 1, clientX: 10, clientY: 10 })
  fireEvent.pointerMove(pad, { pointerId: 1, clientX: 20, clientY: 25 })
  fireEvent.pointerUp(pad, { pointerId: 1, clientX: 20, clientY: 25 })
  expect(canvas.quadraticCurveTo).toHaveBeenCalledOnce()
  await userEvent.click(apply)
  expect(onSave).toHaveBeenCalledWith('Signature', 'drawn', new Uint8Array([137, 80]))
  expect(onUse).toHaveBeenCalledWith(saved)
})

test('typing a name draws it into the signature image', async () => {
  const onSave = vi.fn(async () => saved)
  const user = userEvent.setup()
  render(<SignatureDialog onSave={onSave} onUse={() => {}} onClose={() => {}} />)
  await user.click(screen.getByRole('button', { name: 'Type' }))
  await user.type(screen.getByLabelText('Name to sign'), 'Taylor Reed')
  await user.click(screen.getByRole('button', { name: 'Use signature' }))
  expect(canvas.fillText).toHaveBeenCalledWith('Taylor Reed', expect.any(Number), expect.any(Number), expect.any(Number))
  expect(onSave).toHaveBeenCalledWith('Taylor Reed', 'typed', new Uint8Array([137, 80]))
})

test('image import rejects a non-image even when it has a PNG name', async () => {
  const onSave = vi.fn()
  const user = userEvent.setup()
  render(<SignatureDialog onSave={onSave} onUse={() => {}} onClose={() => {}} />)
  await user.click(screen.getByRole('button', { name: 'Image' }))
  await user.upload(screen.getByLabelText('Signature image'), new File(['invalid'], 'signature.png', { type: 'image/png' }))
  await user.click(screen.getByRole('button', { name: 'Use signature' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Choose a PNG or JPEG signature image.')
  expect(onSave).not.toHaveBeenCalled()
})
