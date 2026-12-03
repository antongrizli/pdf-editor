import { useMemo, useState } from 'react'
import type { RectPt, Signature } from '../api/types'
import AreaHandles from '../textedit/AreaHandles'

type Page = { widthPt: number; heightPt: number }
type Point = { x: number; y: number }

export function stampFrame(point: Point, page: Page, ratio: number): RectPt {
  const w = Math.min(150, page.widthPt, page.heightPt * ratio)
  const h = w / ratio
  return {
    x: Math.max(0, Math.min(point.x, page.widthPt - w)),
    y: Math.max(0, Math.min(point.y, page.heightPt - h)),
    w, h,
  }
}

const style = (rect: RectPt, scale: number) => ({
  left: rect.x * scale, top: rect.y * scale, width: rect.w * scale, height: rect.h * scale,
})

function imageUrl(bytes: number[]) {
  let binary = ''
  for (let offset = 0; offset < bytes.length; offset += 8192) {
    binary += String.fromCharCode(...bytes.slice(offset, offset + 8192))
  }
  return `data:image/png;base64,${btoa(binary)}`
}

interface Props {
  page: Page
  scale: number
  signature: Signature
  busy: boolean
}

export default function SignaturePlacement({ page, scale, signature, busy, onPick }: Props & {
  onPick(rect: RectPt): void
}) {
  const [hover, setHover] = useState<RectPt>()
  const url = useMemo(() => imageUrl(signature.png), [signature.png])
  const ratio = signature.widthPx / signature.heightPx
  return <button type="button" className="signature-placement" disabled={busy} aria-label="Place signature on this page"
    onPointerMove={(event) => {
      const { left, top } = event.currentTarget.getBoundingClientRect()
      setHover(stampFrame({ x: (event.clientX - left) / scale, y: (event.clientY - top) / scale }, page, ratio))
    }}
    onPointerLeave={() => setHover(undefined)}
    onClick={(event) => {
      const { left, top } = event.currentTarget.getBoundingClientRect()
      const point = event.detail === 0 ? { x: 36, y: 36 }
        : { x: (event.clientX - left) / scale, y: (event.clientY - top) / scale }
      onPick(stampFrame(point, page, ratio))
    }}>
    {hover && <img className="signature-ghost" alt="" src={url} style={style(hover, scale)} />}
  </button>
}

export function SignatureAdjustment({ page, scale, signature, rect, original, rotation, busy, onChange, onSave, onRemove, onClose }: Props & {
  rect: RectPt
  original: RectPt
  rotation: number
  onChange(rect: RectPt): void
  onSave(): void
  onRemove(): void
  onClose(): void
}) {
  const url = useMemo(() => imageUrl(signature.png), [signature.png])
  // Keep the proportions of the current frame even if the page was rotated after placement.
  const ratio = original.w / original.h
  const changed = (['x', 'y', 'w', 'h'] as const).some((key) => Math.abs(original[key] - rect[key]) >= 0.01)
  const quarterTurn = Math.abs(rotation) === 90
  const imageRect = quarterTurn
    ? { x: rect.x + (rect.w - rect.h) / 2, y: rect.y + (rect.h - rect.w) / 2, w: rect.h, h: rect.w }
    : rect
  return <>
    {changed && <img className="signature-ghost" alt="" src={url}
      style={{ ...style(imageRect, scale), transform: `rotate(${rotation}deg)` }} />}
    {!busy && <AreaHandles frame={rect} page={page} scale={scale} minLinePt={1} aspectRatio={ratio} onChange={onChange}
      onCancelDrag={() => undefined} label="Signature" />}
    <div className="signature-adjustments" data-text-toolbar="" style={{
      left: Math.max(0, Math.min(rect.x * scale, page.widthPt * scale - 160)),
      top: Math.min((rect.y + rect.h) * scale + 7, page.heightPt * scale - 30),
    }}>
      <button type="button" disabled={busy} onClick={onRemove}>Delete</button>
      <button type="button" disabled={busy} onClick={onClose}>{changed ? 'Cancel' : 'Close'}</button>
      {changed && <button type="button" disabled={busy} onClick={onSave}>Apply</button>}
    </div>
  </>
}
