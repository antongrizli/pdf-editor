import { useRef, useState } from 'react'
import type { Signature, SignatureKind } from '../api/types'
import { normalizeSignatureImage } from '../api/ipc'
import { describeError, isCoreError } from '../errors'
import SignaturePad, { PAD_HEIGHT, PAD_WIDTH } from './SignaturePad'
import SigningDialog from './SigningDialog'

const tabs = [['drawn', 'Draw'], ['typed', 'Type'], ['image', 'Image']] as const

async function canvasPng(canvas: HTMLCanvasElement): Promise<Uint8Array> {
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'))
  if (!blob) throw new Error('The signature could not be rendered.')
  return new Uint8Array(await blob.arrayBuffer())
}

function trimInk(canvas: HTMLCanvasElement): HTMLCanvasElement {
  const ctx = canvas.getContext('2d')
  if (!ctx) return canvas
  const { width, height } = canvas
  const pixels = ctx.getImageData(0, 0, width, height).data
  let left = width, top = height, right = -1, bottom = -1
  for (let i = 3; i < pixels.length; i += 4) {
    if (pixels[i] === 0) continue
    const position = (i - 3) / 4
    const x = position % width, y = Math.floor(position / width)
    left = Math.min(left, x)
    right = Math.max(right, x)
    top = Math.min(top, y)
    bottom = Math.max(bottom, y)
  }
  if (right < left) throw new Error('Draw or type a signature first.')
  const trimmed = document.createElement('canvas')
  trimmed.width = right - left + 9
  trimmed.height = bottom - top + 9
  trimmed.getContext('2d')?.drawImage(canvas, 4 - left, 4 - top)
  return trimmed
}

async function renderName(name: string): Promise<HTMLCanvasElement> {
  const canvas = document.createElement('canvas')
  canvas.width = PAD_WIDTH
  canvas.height = PAD_HEIGHT
  await document.fonts.load('120px "Dancing Script"', name)
  const ctx = canvas.getContext('2d')
  if (!ctx) throw new Error('The signature could not be rendered.')
  ctx.font = '120px "Dancing Script", cursive'
  ctx.fillStyle = '#182437'
  ctx.textBaseline = 'middle'
  ctx.fillText(name, 12, PAD_HEIGHT / 2, PAD_WIDTH - 24)
  return trimInk(canvas)
}

export default function SignatureDialog({ onClose, onUse, onSave }: {
  onClose(): void
  onUse(signature: Signature): void
  onSave(name: string, kind: SignatureKind, bytes: Uint8Array): Promise<Signature | null>
}) {
  const [kind, setKind] = useState<SignatureKind>('drawn')
  const [label, setLabel] = useState('')
  const [name, setName] = useState('')
  const [ink, setInk] = useState(false)
  const [file, setFile] = useState<File>()
  const [save, setSave] = useState(true)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const canvas = useRef<HTMLCanvasElement>(null)
  const pending = useRef(false)
  const hasInput = kind === 'drawn' ? ink : kind === 'typed' ? !!name.trim() : !!file

  async function submit() {
    if (!hasInput || pending.current) return
    pending.current = true
    setBusy(true)
    setError('')
    try {
      let bytes: Uint8Array
      if (kind === 'image' && file) {
        if (file.size > 25 * 1024 * 1024) throw new Error('The image is larger than 25 MB.')
        bytes = new Uint8Array(await file.arrayBuffer())
        const isPng = [137, 80, 78, 71, 13, 10, 26, 10].every((byte, index) => bytes[index] === byte)
        if (!isPng && !(bytes[0] === 255 && bytes[1] === 216)) {
          throw new Error('Choose a PNG or JPEG signature image.')
        }
      } else {
        const drawing = kind === 'typed' ? await renderName(name.trim()) : canvas.current && trimInk(canvas.current)
        if (!drawing) return
        bytes = await canvasPng(drawing)
      }
      const title = label.trim() || (kind === 'typed' ? name.trim() : 'Signature')
      if (save) {
        const saved = await onSave(title, kind, bytes)
        if (saved) onUse(saved)
        else setError('The signature could not be saved to the library.')
      } else {
        const png = await normalizeSignatureImage(bytes)
        const header = new DataView(new Uint8Array(png).buffer)
        onUse({ id: '', name: title, kind, png, widthPx: header.getUint32(16), heightPx: header.getUint32(20) })
      }
    } catch (e) {
      setError(isCoreError(e) ? describeError(e) : e instanceof Error ? e.message : 'The signature could not be prepared.')
    } finally {
      pending.current = false
      setBusy(false)
    }
  }

  return <SigningDialog title="Add signature" busy={busy} onClose={onClose} onSubmit={() => void submit()}>
    <div className="signature-options" aria-label="Signature method" role="group">
      {tabs.map(([value, text]) => <button type="button" key={value} disabled={busy} aria-pressed={kind === value}
        onClick={() => { setKind(value); setError('') }}>{text}</button>)}
    </div>
    <div hidden={kind !== 'drawn'}>
      <SignaturePad canvas={canvas} onInk={() => setInk(true)} />
      <button type="button" disabled={!ink || busy} onClick={() => {
        canvas.current?.getContext('2d')?.clearRect(0, 0, PAD_WIDTH, PAD_HEIGHT)
        setInk(false)
      }}>Clear</button>
    </div>
    {kind === 'typed' && <>
      <label>Name to sign <input value={name} maxLength={80} disabled={busy}
        onChange={(event) => setName(event.target.value)} /></label>
      {name.trim() && <div className="typed-signature">{name}</div>}
    </>}
    {kind === 'image' && <label>Signature image <input type="file" accept="image/png,image/jpeg,.png,.jpg,.jpeg"
      disabled={busy} onChange={(event) => setFile(event.target.files?.[0])} /></label>}
    <label><input type="checkbox" checked={save} disabled={busy} onChange={(event) => setSave(event.target.checked)} /> Save to library</label>
    {save && <label>Library name <input value={label} placeholder="Signature" maxLength={80} disabled={busy}
      onChange={(event) => setLabel(event.target.value)} /></label>}
    {error && <p role="alert">{error}</p>}
    <div className="modal-actions">
      <button type="button" disabled={busy} onClick={onClose}>Cancel</button>
      <button type="submit" disabled={busy || !hasInput}>{busy ? 'Preparing…' : 'Use signature'}</button>
    </div>
  </SigningDialog>
}
