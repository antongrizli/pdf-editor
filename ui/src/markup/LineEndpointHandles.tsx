import { useEffect, useRef, useState } from 'react'
import type { PointerEvent } from 'react'
import type { ShapeEndpoints } from '../api/types'
import './LineEndpointHandles.css'

interface Props {
  endpoints: ShapeEndpoints
  page: { widthPt: number; heightPt: number }
  scale: number
  busy: boolean
  onCommit(endpoints: ShapeEndpoints): void
}

type EndpointIndex = 0 | 1
interface Drag {
  index: EndpointIndex
  pointer: number
  x: number
  y: number
}

const NUDGES: Record<string, [number, number]> = {
  ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1],
}

export default function LineEndpointHandles({ endpoints, page, scale, busy, onCommit }: Props) {
  const drag = useRef<Drag | null>(null)
  const [preview, setPreview] = useState<ShapeEndpoints | null>(null)
  const shown = preview ?? endpoints

  function cancel() {
    drag.current = null
    setPreview(null)
  }

  useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || !drag.current) return
      event.preventDefault()
      event.stopPropagation()
      cancel()
    }
    window.addEventListener('keydown', escape, true)
    return () => window.removeEventListener('keydown', escape, true)
  }, [])

  function move(index: EndpointIndex, dx: number, dy: number): ShapeEndpoints {
    const [x, y] = endpoints[index]
    const next: ShapeEndpoints = [...endpoints]
    next[index] = [
      Math.max(0, Math.min(page.widthPt, x + dx)),
      Math.max(0, Math.min(page.heightPt, y + dy)),
    ]
    return next
  }

  function commit(index: EndpointIndex, dx: number, dy: number) {
    const next = move(index, dx, dy)
    const [[ax, ay], [bx, by]] = next
    if (busy || Math.hypot(bx - ax, by - ay) < 0.01) return
    if (next[index][0] !== endpoints[index][0] || next[index][1] !== endpoints[index][1]) {
      onCommit(next)
    }
  }

  function pointerMove(event: PointerEvent<HTMLButtonElement>, finished: boolean) {
    const current = drag.current
    if (!current || current.pointer !== event.pointerId) return
    const dx = (event.clientX - current.x) / scale
    const dy = (event.clientY - current.y) / scale
    if (finished) {
      cancel()
      commit(current.index, dx, dy)
    } else {
      setPreview(move(current.index, dx, dy))
    }
  }

  return (
    <div role="group" aria-label="Line endpoints" data-text-toolbar="">
      {preview && (
        <svg className="shape-preview line-endpoint-preview" viewBox={`0 0 ${page.widthPt} ${page.heightPt}`}
          preserveAspectRatio="none" aria-hidden="true">
          <line x1={shown[0][0]} y1={shown[0][1]} x2={shown[1][0]} y2={shown[1][1]}
            stroke="var(--on-paper-accent)" strokeWidth={2} strokeDasharray="4 3" vectorEffect="non-scaling-stroke" />
        </svg>
      )}
      {([0, 1] as const).map((index) => (
        <button key={index} type="button" className="line-endpoint-handle"
          aria-label={index === 0 ? 'Move line start' : 'Move line end'}
          style={{ left: shown[index][0] * scale, top: shown[index][1] * scale }}
          disabled={busy}
          onPointerDown={(event) => {
            if (event.button !== 0 || drag.current || !Number.isFinite(scale) || scale <= 0) return
            event.preventDefault()
            event.stopPropagation()
            event.currentTarget.focus()
            event.currentTarget.setPointerCapture?.(event.pointerId)
            drag.current = { index, pointer: event.pointerId, x: event.clientX, y: event.clientY }
          }}
          onPointerMove={(event) => pointerMove(event, false)}
          onPointerUp={(event) => pointerMove(event, true)}
          onPointerCancel={(event) => { if (drag.current?.pointer === event.pointerId) cancel() }}
          onLostPointerCapture={(event) => { if (drag.current?.pointer === event.pointerId) cancel() }}
          onKeyDown={(event) => {
            const direction = NUDGES[event.key]
            if (!direction || drag.current) return
            event.preventDefault()
            event.stopPropagation()
            const step = event.shiftKey ? 10 : 1
            commit(index, direction[0] * step, direction[1] * step)
          }}
        />
      ))}
    </div>
  )
}
