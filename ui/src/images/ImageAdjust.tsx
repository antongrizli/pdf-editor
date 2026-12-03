import { useEffect, useRef, useState } from 'react'
import type { RectPt } from '../api/types'
import AreaHandles from '../textedit/AreaHandles'

interface Props {
  image: { rect: RectPt }
  kind?: 'image' | 'path'
  page: { widthPt: number; heightPt: number }
  scale: number
  /** Another edit is running: nothing is sent. */
  busy: boolean
  onApply(rect: RectPt): void
  onReplace?(file: File): void
  onDelete(): void
}

function typing(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null
  return !!el && (el.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName))
}

/** The chosen image: handles that keep its proportions (Shift frees them), Replace and Delete. */
export default function ImageAdjust({ image, kind = 'image', page, scale, busy, onApply, onReplace, onDelete }: Props) {
  const [frame, setFrame] = useState<RectPt>(image.rect)
  const [shift, setShift] = useState(false)
  const input = useRef<HTMLInputElement>(null)
  const ratio = image.rect.w / image.rect.h

  useEffect(() => {
    const down = (event: KeyboardEvent) => {
      if (event.key === 'Shift') setShift(true)
      else if ((event.key === 'Delete' || event.key === 'Backspace') && !typing(event.target) && !busy) {
        event.preventDefault()
        onDelete()
      }
    }
    const up = (event: KeyboardEvent) => { if (event.key === 'Shift') setShift(false) }
    const blur = () => setShift(false)
    window.addEventListener('keydown', down)
    window.addEventListener('keyup', up)
    window.addEventListener('blur', blur)
    return () => {
      window.removeEventListener('keydown', down)
      window.removeEventListener('keyup', up)
      window.removeEventListener('blur', blur)
    }
  }, [busy, onDelete])

  return (
    <>
      <AreaHandles
        frame={frame}
        page={page}
        scale={scale}
        minLinePt={0.5}
        minWidthPt={0.5}
        label={kind === 'image' ? 'Image' : 'Path'}
        moveOnly={kind === 'path'}
        aspectRatio={shift || kind === 'path' ? undefined : ratio}
        onChange={setFrame}
        onCommit={(next) => { if (!busy) onApply(next) }}
        onCancelDrag={() => setFrame(image.rect)}
      />
      <div className="annotation-bar image-bar" style={{ left: image.rect.x * scale, top: Math.max(0, image.rect.y * scale - 34) }}>
        {onReplace && (
          <>
            <button type="button" disabled={busy} onClick={() => input.current?.click()}>Replace image</button>
            <input
              ref={input}
              type="file"
              hidden
              aria-label="Replacement image file"
              accept="image/png,image/jpeg,.png,.jpg,.jpeg"
              onChange={(event) => {
                const file = event.target.files?.[0]
                event.target.value = ''
                if (file && !busy) onReplace(file)
              }}
            />
          </>
        )}
        <button type="button" disabled={busy} onClick={onDelete}>Delete {kind}</button>
      </div>
    </>
  )
}
