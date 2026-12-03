import { useEffect, useRef, useState } from 'react'
import type { PointerEvent as ReactPointerEvent } from 'react'
import type { Rgb } from './markupTools'

type Point = [number, number]

interface Props {
  scale: number
  color: Rgb
  width: number
  /** All strokes drawn so far, in page points; sent once, when the user presses Done or Enter. */
  onDone(strokes: Point[][]): void
  /** Escape: the strokes are discarded. */
  onCancel(): void
}

function typing(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null
  return !!el && (el.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName))
}

/** Collects freehand strokes on one page and shows them live; one drawing becomes one annotation. */
export default function InkLayer({ scale, color, width, onDone, onCancel }: Props) {
  const [strokes, setStrokes] = useState<Point[][]>([])
  const [current, setCurrent] = useState<Point[] | null>(null)
  const surface = useRef<HTMLDivElement>(null)
  const drawing = useRef<Point[] | null>(null)
  const strokesRef = useRef(strokes)
  useEffect(() => { strokesRef.current = strokes }, [strokes])

  function point(event: ReactPointerEvent): Point {
    const box = surface.current?.getBoundingClientRect()
    return [(event.clientX - (box?.left ?? 0)) / scale, (event.clientY - (box?.top ?? 0)) / scale]
  }

  /** Sends the drawing once and clears it, so Done, Enter or a double click cannot add it twice. */
  function finish() {
    const drawn = strokesRef.current
    if (drawn.length === 0) return
    strokesRef.current = []
    setStrokes([])
    onDone(drawn)
  }

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (typing(event.target)) return
      if (event.key === 'Enter') {
        event.preventDefault()
        const drawn = strokesRef.current
        if (drawn.length === 0) return
        strokesRef.current = []
        setStrokes([])
        onDone(drawn)
      } else if (event.key === 'Escape') {
        setStrokes([])
        onCancel()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onDone, onCancel])

  function onDown(event: ReactPointerEvent) {
    if (event.button !== 0) return
    event.preventDefault()
    surface.current?.setPointerCapture?.(event.pointerId)
    drawing.current = [point(event)]
    setCurrent(drawing.current)
  }

  function onMove(event: ReactPointerEvent) {
    if (!drawing.current) return
    drawing.current = [...drawing.current, point(event)]
    setCurrent(drawing.current)
  }

  function onUp(event: ReactPointerEvent) {
    const stroke = drawing.current
    if (!stroke) return
    drawing.current = null
    const end = point(event)
    const last = stroke[stroke.length - 1]
    const done = last[0] === end[0] && last[1] === end[1] ? stroke : [...stroke, end]
    setCurrent(null)
    setStrokes((previous) => [...previous, done])
  }

  function onCancelPointer() {
    drawing.current = null
    setCurrent(null)
  }

  const [r, g, b] = color
  const draw = [...strokes, ...(current ? [current] : [])]
  return (
    <div ref={surface} className="ink-layer" onPointerDown={onDown} onPointerMove={onMove} onPointerUp={onUp} onPointerCancel={onCancelPointer}>
      <svg className="ink-preview" aria-hidden="true">
        {draw.map((stroke, index) => stroke.length === 1
          ? <circle key={index} cx={stroke[0][0] * scale} cy={stroke[0][1] * scale} r={(width * scale) / 2} fill={`rgb(${r},${g},${b})`} />
          : <polyline key={index} fill="none" stroke={`rgb(${r},${g},${b})`} strokeWidth={width * scale} strokeLinecap="round" strokeLinejoin="round"
              points={stroke.map(([x, y]) => `${x * scale},${y * scale}`).join(' ')} />)}
      </svg>
      {strokes.length > 0 && (
        <button type="button" className="ink-done" onPointerDown={(event) => event.stopPropagation()} onClick={finish}>Done</button>
      )}
    </div>
  )
}
