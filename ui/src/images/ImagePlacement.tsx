import { useEffect, useRef, useState } from 'react'
import type { PointerEvent as ReactPointerEvent } from 'react'
import type { RectPt } from '../api/types'

interface Props {
  page: { widthPt: number; heightPt: number }
  scale: number
  /** Height divided by width of the picture. */
  aspect: number
  onPlace(rect: RectPt): void
  onCancel(): void
}

type Point = [number, number]

const MIN_WIDTH_PT = 24
const DRAG_PT = 3

/** The box for a picture of `aspect` that is `width` wide with its top-left at `at`, kept on the page. */
function boxAt(page: Props['page'], aspect: number, at: Point, width: number): RectPt {
  let w = Math.max(MIN_WIDTH_PT, Math.min(width, page.widthPt))
  let h = w * aspect
  if (h > page.heightPt) {
    h = page.heightPt
    w = h / aspect
  }
  return {
    x: Math.min(Math.max(0, at[0]), Math.max(0, page.widthPt - w)),
    y: Math.min(Math.max(0, at[1]), Math.max(0, page.heightPt - h)),
    w,
    h,
  }
}

/**
 * Placing a chosen picture: a click puts it a third of the page wide at that point, a drag sets its
 * width (the height follows the picture's aspect). Escape cancels.
 */
export default function ImagePlacement({ page, scale, aspect, onPlace, onCancel }: Props) {
  const surface = useRef<HTMLDivElement>(null)
  const start = useRef<Point | null>(null)
  const [ghost, setGhost] = useState<RectPt | null>(null)

  useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault()
        onCancel()
      }
    }
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  }, [onCancel])

  function point(event: ReactPointerEvent): Point {
    const box = surface.current?.getBoundingClientRect()
    return [(event.clientX - (box?.left ?? 0)) / scale, (event.clientY - (box?.top ?? 0)) / scale]
  }

  function box(from: Point, to: Point): RectPt {
    const dragged = Math.hypot(to[0] - from[0], to[1] - from[1]) > DRAG_PT
    const width = dragged ? Math.abs(to[0] - from[0]) : page.widthPt / 3
    return boxAt(page, aspect, dragged ? [Math.min(from[0], to[0]), from[1]] : from, width)
  }

  function onDown(event: ReactPointerEvent) {
    if (event.button !== 0) return
    event.preventDefault()
    surface.current?.setPointerCapture?.(event.pointerId)
    start.current = point(event)
  }

  function onMove(event: ReactPointerEvent) {
    const from = start.current
    if (from) setGhost(box(from, point(event)))
  }

  function onUp(event: ReactPointerEvent) {
    const from = start.current
    start.current = null
    setGhost(null)
    if (from) onPlace(box(from, point(event)))
  }

  function onCancelPointer() {
    start.current = null
    setGhost(null)
  }

  return (
    <div ref={surface} className="image-placement" onPointerDown={onDown} onPointerMove={onMove} onPointerUp={onUp} onPointerCancel={onCancelPointer}>
      {ghost && (
        <div className="image-ghost" style={{ left: ghost.x * scale, top: ghost.y * scale, width: ghost.w * scale, height: ghost.h * scale }} />
      )}
    </div>
  )
}
