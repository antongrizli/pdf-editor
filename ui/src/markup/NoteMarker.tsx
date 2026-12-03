import { useRef, useState } from 'react'
import type { PointerEvent } from 'react'
import type { RectPt } from '../api/types'
import { dragFrame } from '../textedit/frameGeometry'

interface Props {
  rect: RectPt
  page: { widthPt: number; heightPt: number }
  scale: number
  selected: boolean
  onClick(): void
  onMove?(rect: RectPt): void
}

const MOVES: Record<string, [number, number]> = {
  ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1],
}

export default function NoteMarker({ rect, page, scale, selected, onClick, onMove }: Props) {
  const pointer = useRef<{ id: number; x: number; y: number }>()
  const suppressClick = useRef(false)
  const [preview, setPreview] = useState<RectPt>()
  const shown = preview ?? rect

  function moved(x: number, y: number) {
    return dragFrame(rect, 'move', { x, y }, page, rect.h, 0, rect.w)
  }

  function finish() {
    pointer.current = undefined
    setPreview(undefined)
  }

  function track(event: PointerEvent<HTMLButtonElement>, done: boolean) {
    const start = pointer.current
    if (!start || event.pointerId !== start.id) return
    const dx = event.clientX - start.x
    const dy = event.clientY - start.y
    if (Math.hypot(dx, dy) >= 3) suppressClick.current = true
    const next = suppressClick.current ? moved(dx / scale, dy / scale) : rect
    if (done) {
      finish()
      if (next.x !== rect.x || next.y !== rect.y) onMove?.(next)
    } else if (suppressClick.current) {
      setPreview(next)
    }
  }

  return <button
    type="button"
    className={`markup-annotation${selected ? ' markup-annotation-selected' : ''}${onMove ? ' markup-note-draggable' : ''}${preview ? ' markup-note-dragging' : ''}`}
    aria-label="Text annotation"
    aria-pressed={selected}
    title={onMove ? 'Click to read the note. Drag to move it.' : 'Read note'}
    style={{ left: shown.x * scale, top: shown.y * scale, width: shown.w * scale, height: shown.h * scale }}
    onPointerDown={(event) => {
      if (!onMove || event.button !== 0 || pointer.current || !Number.isFinite(scale) || scale <= 0) return
      suppressClick.current = false
      pointer.current = { id: event.pointerId, x: event.clientX, y: event.clientY }
      event.currentTarget.focus({ preventScroll: true })
      event.currentTarget.setPointerCapture?.(event.pointerId)
    }}
    onPointerMove={(event) => track(event, false)}
    onPointerUp={(event) => track(event, true)}
    onPointerCancel={(event) => { if (pointer.current?.id === event.pointerId) finish() }}
    onLostPointerCapture={(event) => { if (pointer.current?.id === event.pointerId) finish() }}
    onClick={(event) => {
      if (suppressClick.current && event.detail > 0) {
        suppressClick.current = false
        return
      }
      onClick()
    }}
    onKeyDown={(event) => {
      if (event.key === 'Escape' && pointer.current) {
        event.preventDefault()
        event.stopPropagation()
        finish()
        return
      }
      const direction = MOVES[event.key]
      if (!onMove || !direction || pointer.current) return
      event.preventDefault()
      event.stopPropagation()
      const step = event.shiftKey ? 10 : 1
      const next = moved(direction[0] * step, direction[1] * step)
      if (next.x !== rect.x || next.y !== rect.y) onMove(next)
    }}
  />
}
