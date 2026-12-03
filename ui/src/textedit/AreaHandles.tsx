import { useEffect, useRef, useState } from 'react'
import type { KeyboardEvent as ReactKeyEvent, PointerEvent } from 'react'
import type { RectPt } from '../api/types'
import { dragFrame, dragImageFrame } from './frameGeometry'
import type { Handle } from './frameGeometry'

interface Props {
  frame: RectPt
  page: { widthPt: number; heightPt: number }
  scale: number
  /** One line of the area's text, the shortest height it can be dragged to. */
  minLinePt: number
  minWidthPt?: number
  label?: string
  aspectRatio?: number
  onChange(frame: RectPt): void
  /** The drag was released (or a key nudged the frame): the final frame, only when it changed. */
  onCommit?(frame: RectPt): void
  /** Only the move grip, for areas that keep their size. */
  moveOnly?: boolean
  /** Escape ended a drag; the frame was already restored through `onChange`. */
  onCancelDrag(): void
}

interface Drag { handle: Handle; pointer: number; x: number; y: number; frame: RectPt; latest: RectPt }

const HANDLES: { handle: Handle; label: string; className: string }[] = [
  { handle: 'move', label: 'Move text area', className: 'area-handle-move' },
  { handle: 'left', label: 'Resize width (left)', className: 'area-handle-left' },
  { handle: 'right', label: 'Resize width (right)', className: 'area-handle-right' },
  { handle: 'bottom', label: 'Resize height', className: 'area-handle-bottom' },
]

/**
 * Handles around the active text area. The body is the text editor, so moving uses a grip
 * above the top edge; the left, right and bottom edges resize. Everything reports a new frame
 * in page points; the caller decides what to preview and commit.
 */
export default function AreaHandles({ frame, page, scale, minLinePt, minWidthPt, label, aspectRatio, onChange, onCommit, moveOnly, onCancelDrag }: Props) {
  const drag = useRef<Drag | null>(null)
  const [dragging, setDragging] = useState(false)

  useEffect(() => {
    if (!dragging) return
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      event.stopPropagation()
      const current = drag.current
      drag.current = null
      setDragging(false)
      if (current) {
        onChange(current.frame)
        onCancelDrag()
      }
    }
    window.addEventListener('keydown', escape, true)
    return () => window.removeEventListener('keydown', escape, true)
  }, [dragging, onChange, onCancelDrag])

  function end() {
    drag.current = null
    setDragging(false)
  }

  function down(handle: Handle, event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0 || !Number.isFinite(scale) || scale <= 0) return
    event.preventDefault()
    event.stopPropagation()
    drag.current = { handle, pointer: event.pointerId, x: event.clientX, y: event.clientY, frame, latest: frame }
    event.currentTarget.setPointerCapture?.(event.pointerId)
    setDragging(true)
  }

  function move(event: PointerEvent<HTMLDivElement>) {
    const current = drag.current
    if (!current || current.pointer !== event.pointerId) return
    const delta = { x: (event.clientX - current.x) / scale, y: (event.clientY - current.y) / scale }
    const next = aspectRatio ? dragImageFrame(current.frame, current.handle, delta, page, aspectRatio)
      : dragFrame(current.frame, current.handle, delta, page, minLinePt, minWidthPt === undefined ? undefined : 0, minWidthPt)
    current.latest = next
    onChange(next)
  }

  function key(handle: Handle, event: ReactKeyEvent<HTMLDivElement>) {
    const step = event.shiftKey ? 10 : 1
    const arrows: Record<string, [number, number]> = {
      ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step],
    }
    const [x, y] = arrows[event.key] ?? [0, 0]
    const applies = handle === 'move' ? x !== 0 || y !== 0
      : handle === 'bottom' ? y !== 0 : x !== 0
    if (!applies) return
    event.preventDefault()
    event.stopPropagation()
    const next = aspectRatio ? dragImageFrame(frame, handle, { x, y }, page, aspectRatio)
      : dragFrame(frame, handle, { x, y }, page, minLinePt, 0, minWidthPt)
    onChange(next)
    onCommit?.(next)
  }

  return (
    <div
      className="area-handles"
      role="group"
      aria-label={label ? `${label} handles` : 'Text area handles'}
      data-text-toolbar=""
      style={{ left: frame.x * scale, top: frame.y * scale, width: frame.w * scale, height: frame.h * scale }}
    >
      {(moveOnly ? HANDLES.filter((entry) => entry.handle === 'move') : HANDLES).map(({ handle, label: handleLabel, className }) => (
        <div
          key={handle}
          className={`area-handle ${className}`}
          role="separator"
          aria-label={label && handle === 'move' ? `Move ${label.toLowerCase()}` : handleLabel}
          tabIndex={0}
          onKeyDown={(event) => key(handle, event)}
          aria-orientation={handle === 'left' || handle === 'right' ? 'vertical' : 'horizontal'}
          onPointerDown={(event) => down(handle, event)}
          onPointerMove={move}
          onPointerUp={(event) => {
            const current = drag.current
            if (!current || current.pointer !== event.pointerId) return
            event.currentTarget.releasePointerCapture?.(event.pointerId)
            end()
            const last = current.latest
            if (last.x !== current.frame.x || last.y !== current.frame.y || last.w !== current.frame.w || last.h !== current.frame.h) onCommit?.(last)
          }}
          onPointerCancel={end}
        />
      ))}
    </div>
  )
}
