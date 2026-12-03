import { useRef, useState } from 'react'
import type { PointerEvent } from 'react'
import type { RectPt } from '../api/types'
import { boxFromPointer } from './boxGeometry'

interface Props {
  page: { widthPt: number; heightPt: number }
  scale: number
  onBox(rect: RectPt): void
}

/** Draws a box on one page. Escape (leaving the tool) is handled once by the text edit layer. */
export default function BoxDrawLayer({ page, scale, onBox }: Props) {
  const start = useRef<{ x: number; y: number; pointer: number } | null>(null)
  const [band, setBand] = useState<RectPt | null>(null)

  function point(event: PointerEvent<HTMLDivElement>) {
    const bounds = event.currentTarget.getBoundingClientRect()
    return { x: event.clientX - bounds.left, y: event.clientY - bounds.top }
  }

  function cancel() {
    start.current = null
    setBand(null)
  }

  return (
    <div
      className="text-box-draw-layer"
      aria-label="Draw a text box"
      style={{ position: 'absolute', inset: 0, cursor: 'crosshair', touchAction: 'none', zIndex: 3 }}
      onPointerDown={event => {
        if (event.button !== 0 || !Number.isFinite(scale) || scale <= 0) return
        event.preventDefault()
        event.stopPropagation()
        start.current = { ...point(event), pointer: event.pointerId }
        event.currentTarget.setPointerCapture?.(event.pointerId)
      }}
      onPointerMove={event => {
        const initial = start.current
        if (!initial || initial.pointer !== event.pointerId) return
        setBand(boxFromPointer(initial, point(event), scale, page))
      }}
      onPointerUp={event => {
        const initial = start.current
        if (!initial || initial.pointer !== event.pointerId) return
        event.preventDefault()
        event.stopPropagation()
        const rect = boxFromPointer(initial, point(event), scale, page)
        cancel()
        event.currentTarget.releasePointerCapture?.(event.pointerId)
        onBox(rect)
      }}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
    >
      {band && <div className="text-box-band" aria-hidden="true" style={{
        position: 'absolute', pointerEvents: 'none', left: band.x * scale, top: band.y * scale,
        width: band.w * scale, height: band.h * scale,
      }} />}
    </div>
  )
}
