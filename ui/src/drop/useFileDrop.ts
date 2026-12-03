import { useEffect, useRef, useState } from 'react'
import type { DropEnter, DropFiles, DropPoint } from '../api/events'
import { listenDrop } from '../api/events'
import { thumbDropIndex } from '../viewer/thumbSelection'
import type { DropDecision, DropState } from './decideDrop'
import { decideDrop, dropBanner, overlayLabel } from './decideDrop'

export interface FileDropOptions {
  /** Read on every event, so a dialog or block opened mid-drag is seen. */
  state(): DropState
  onOpen(paths: string[]): void
  onAsk(paths: string[]): void
  /** `before` is the strip's insertion index, or null to insert at the end of the document. */
  onInsert(paths: string[], before: number | null): void
  onBanner(message: string): void
  /** A drop is about to be handled (the page context menu closes). */
  onDropStart(): void
}

const stripIndexAt = (p: DropPoint): number | null =>
  thumbDropIndex(document.elementFromPoint?.(p.x, p.y) ?? null, p.y)

/** Follows this window's drop events: the overlay label, the strip drop line, and the dropped files. */
export function useFileDrop(opts: FileDropOptions): { overlay: string | null; stripBefore: number | null } {
  const [overlay, setOverlay] = useState<string | null>(null)
  const [stripBefore, setStripBefore] = useState<number | null>(null)
  const optsRef = useRef(opts)
  useEffect(() => {
    optsRef.current = opts
  })

  useEffect(() => {
    let entered: DropEnter | null = null
    const show = (p: DropPoint) => {
      if (!entered) return
      const d: DropDecision = decideDrop(optsRef.current.state())
      setOverlay(overlayLabel(entered, d))
      setStripBefore(d === 'insert' && entered.pdfCount > 0 && !entered.tooMany ? stripIndexAt(p) : null)
    }
    const clear = () => {
      entered = null
      setOverlay(null)
      setStripBefore(null)
    }
    const handlers = {
      enter(e: DropEnter) {
        entered = e
        show(e)
      },
      over(p: DropPoint) {
        show(p)
      },
      leave: clear,
      drop(f: DropFiles) {
        clear()
        const o = optsRef.current
        o.onDropStart()
        const d = decideDrop(o.state())
        const banner = dropBanner(f, d)
        if (banner) o.onBanner(banner)
        if (f.tooMany || f.paths.length === 0) return
        if (d === 'open') o.onOpen(f.paths)
        else if (d === 'ask') o.onAsk(f.paths)
        else if (d === 'insert') o.onInsert(f.paths, stripIndexAt(f))
      },
    }

    let disposed = false
    let stop: (() => void) | undefined
    void listenDrop(handlers)
      .then((s) => (disposed ? s() : (stop = s)))
      .catch((e: unknown) => {
        if (!disposed) optsRef.current.onBanner(String(e))
      })
    return () => {
      disposed = true
      stop?.()
    }
  }, [])

  return { overlay, stripBefore }
}
