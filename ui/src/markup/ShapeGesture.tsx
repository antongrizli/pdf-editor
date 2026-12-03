import { useRef, useState } from 'react'
import type { PointerEvent } from 'react'
import type { ShapeKind, ShapeSpec } from '../api/types'
import { isClosedShape } from './markupTools'
import type { Rgb } from './markupTools'

type Point = [number, number]

interface Props {
  kind: ShapeKind
  page: { widthPt: number; heightPt: number }
  scale: number
  stroke: Rgb
  width: number
  fill?: Rgb
  busy: boolean
  onDraw(spec: ShapeSpec): void
}

export default function ShapeGesture({ kind, page, scale, stroke, width, fill, busy, onDraw }: Props) {
  const start = useRef<{ id: number; point: Point } | null>(null)
  const [preview, setPreview] = useState<ShapeSpec>()
  const closed = isClosedShape(kind)
  const { widthPt, heightPt } = page

  function point(event: PointerEvent<HTMLDivElement>): Point {
    const box = event.currentTarget.getBoundingClientRect()
    return [
      Math.max(0, Math.min(widthPt, (event.clientX - box.left) / scale)),
      Math.max(0, Math.min(heightPt, (event.clientY - box.top) / scale)),
    ]
  }

  function geometry(from: Point, to: Point, shift: boolean): ShapeSpec {
    let [dx, dy] = [to[0] - from[0], to[1] - from[1]]
    if (shift && (dx !== 0 || dy !== 0)) {
      if (closed) {
        const side = Math.min(Math.abs(dx), Math.abs(dy))
        dx = Math.sign(dx) * side
        dy = Math.sign(dy) * side
      } else {
        const angle = Math.round(Math.atan2(dy, dx) / (Math.PI / 4)) * Math.PI / 4
        const x = Math.cos(angle)
        const y = Math.sin(angle)
        const limit = (origin: number, direction: number, extent: number) =>
          Math.abs(direction) < 1e-6 ? Infinity : (direction > 0 ? extent - origin : -origin) / direction
        const length = Math.min(Math.hypot(dx, dy), limit(from[0], x, widthPt), limit(from[1], y, heightPt))
        dx = Math.abs(x) < 1e-6 ? 0 : x * length
        dy = Math.abs(y) < 1e-6 ? 0 : y * length
      }
    }
    const end: Point = [from[0] + dx, from[1] + dy]
    const rect = { x: Math.min(from[0], end[0]), y: Math.min(from[1], end[1]), w: Math.abs(dx), h: Math.abs(dy) }
    return closed ? { kind, rect, stroke, width, fill } : { kind, rect, stroke, width, fromTo: [from, end] }
  }

  function cancel() {
    start.current = null
    setPreview(undefined)
  }

  function cancelPointer(event: PointerEvent<HTMLDivElement>) {
    if (start.current?.id === event.pointerId) cancel()
  }

  return (
    <div className="shape-gesture"
      onPointerDown={(event) => {
        if (busy || start.current || event.button !== 0) return
        event.preventDefault()
        start.current = { id: event.pointerId, point: point(event) }
        event.currentTarget.setPointerCapture?.(event.pointerId)
      }}
      onPointerMove={(event) => {
        if (start.current && start.current.id === event.pointerId) {
          setPreview(geometry(start.current.point, point(event), event.shiftKey))
        }
      }}
      onPointerUp={(event) => {
        if (!start.current || start.current.id !== event.pointerId) return
        const spec = geometry(start.current.point, point(event), event.shiftKey)
        cancel()
        if (closed ? spec.rect.w >= 0.5 && spec.rect.h >= 0.5 : Math.hypot(spec.rect.w, spec.rect.h) >= 0.5) onDraw(spec)
      }}
      onPointerCancel={cancelPointer}
      onLostPointerCapture={cancelPointer}
    >
      {preview && <svg className="shape-preview" viewBox={`0 0 ${widthPt} ${heightPt}`} preserveAspectRatio="none" aria-hidden="true">
        <ShapePreview spec={preview} />
      </svg>}
    </div>
  )
}

function ShapePreview({ spec }: { spec: ShapeSpec }) {
  const { x, y, w, h } = spec.rect
  const stroke = `rgb(${spec.stroke.join(',')})`
  const fill = spec.fill ? `rgb(${spec.fill.join(',')})` : 'none'
  const style = { stroke, fill, strokeWidth: spec.width }
  if (isClosedShape(spec.kind)) {
    if (w === 0 || h === 0) return null
    const inset = Math.min(spec.width / 2, Math.min(w, h) / 4)
    return (
      <svg x={x} y={y} width={w} height={h} viewBox={`0 0 ${w} ${h}`} overflow="hidden">
        {spec.kind === 'rectangle'
          ? <rect x={inset} y={inset} width={w - 2 * inset} height={h - 2 * inset} {...style} />
          : <ellipse cx={w / 2} cy={h / 2} rx={w / 2 - inset} ry={h / 2 - inset} {...style} />}
      </svg>
    )
  }
  if (!spec.fromTo) return null
  const [[ax, ay], [bx, by]] = spec.fromTo
  const length = Math.hypot(bx - ax, by - ay)
  if (length === 0) return null
  const ux = (bx - ax) / length
  const uy = (by - ay) / length
  const head = Math.min(Math.max(spec.width * 3, 7), length * 0.75)
  const [cx, cy] = [bx - ux * head, by - uy * head]
  const half = head * 0.45
  return (
    <g {...style} strokeLinecap="round" strokeLinejoin="round">
      <line x1={ax} y1={ay} x2={bx} y2={by} />
      {spec.kind === 'arrow' && <polyline points={`${cx - uy * half},${cy + ux * half} ${bx},${by} ${cx + uy * half},${cy - ux * half}`} />}
    </g>
  )
}
