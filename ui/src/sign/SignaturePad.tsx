import { useRef } from 'react'
import type { PointerEvent } from 'react'

export const PAD_WIDTH = 900
export const PAD_HEIGHT = 300

interface Point { x: number; y: number }
interface Stroke { pointer: number; last: Point; midpoint: Point }

export default function SignaturePad({ canvas, onInk }: {
  canvas: React.RefObject<HTMLCanvasElement>
  onInk(): void
}) {
  const stroke = useRef<Stroke>()
  function point(event: PointerEvent<HTMLCanvasElement>): Point {
    const rect = event.currentTarget.getBoundingClientRect()
    return {
      x: (event.clientX - rect.left) * PAD_WIDTH / (rect.width || PAD_WIDTH),
      y: (event.clientY - rect.top) * PAD_HEIGHT / (rect.height || PAD_HEIGHT),
    }
  }
  function start(event: PointerEvent<HTMLCanvasElement>) {
    if (event.button !== 0 || stroke.current) return
    const ctx = event.currentTarget.getContext('2d')
    if (!ctx) return
    const p = point(event)
    stroke.current = { pointer: event.pointerId, last: p, midpoint: p }
    event.currentTarget.setPointerCapture?.(event.pointerId)
    ctx.fillStyle = ctx.strokeStyle = '#182437'
    ctx.lineCap = 'round'
    ctx.lineJoin = 'round'
    ctx.lineWidth = 6
    ctx.beginPath()
    ctx.arc(p.x, p.y, 3, 0, Math.PI * 2)
    ctx.fill()
    onInk()
  }
  function move(event: PointerEvent<HTMLCanvasElement>) {
    const active = stroke.current
    if (!active || active.pointer !== event.pointerId) return
    const ctx = event.currentTarget.getContext('2d')
    if (!ctx) return
    const next = point(event)
    const midpoint = { x: (active.last.x + next.x) / 2, y: (active.last.y + next.y) / 2 }
    ctx.beginPath()
    ctx.moveTo(active.midpoint.x, active.midpoint.y)
    ctx.quadraticCurveTo(active.last.x, active.last.y, midpoint.x, midpoint.y)
    ctx.stroke()
    stroke.current = { pointer: active.pointer, last: next, midpoint }
  }
  function end(event: PointerEvent<HTMLCanvasElement>) {
    if (stroke.current?.pointer !== event.pointerId) return
    const { midpoint, last } = stroke.current
    const ctx = event.currentTarget.getContext('2d')
    if (ctx) {
      ctx.beginPath()
      ctx.moveTo(midpoint.x, midpoint.y)
      ctx.lineTo(last.x, last.y)
      ctx.stroke()
    }
    stroke.current = undefined
  }
  return <canvas ref={canvas} className="signature-pad" aria-label="Draw your signature"
    width={PAD_WIDTH} height={PAD_HEIGHT} onPointerDown={start} onPointerMove={move}
    onPointerUp={end} onPointerCancel={end} onLostPointerCapture={end} />
}
