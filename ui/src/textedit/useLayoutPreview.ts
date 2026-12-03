import type { JSONContent } from '@tiptap/core'
import { useEffect, useRef, useState } from 'react'
import { previewScanEdit, previewTextBox, previewTextLayout } from '../api/ipc'
import type { DocId, LayoutPreview, RectPt, TextBlock } from '../api/types'
import { useLatestSearch } from '../viewer/useLatestSearch'

export const PREVIEW_DEBOUNCE_MS = 150

interface PreviewResult {
  docId: DocId
  page: number
  block: number
  revision: number
  content: JSONContent
  box?: RectPt
  preparationId?: string
  frame?: RectPt
  preview: LayoutPreview
}

export function useLayoutPreview(
  active: { page: number; block: TextBlock; box?: RectPt; scan?: { preparationId: string } } | null,
  content: JSONContent | null,
  docId: DocId | null,
  /** Where the area is being dragged to. Previews then go out at once, one at a time. */
  frame?: RectPt,
): LayoutPreview | null {
  const preparationId = active?.scan?.preparationId
  const box = active?.box
  const page = active?.page
  const block = active?.block.id
  const revision = active?.block.revision
  const latest = useLatestSearch<LayoutPreview>(docId)
  const [result, setResult] = useState<PreviewResult | null>(null)
  const flight = useRef<{ running: boolean; queued: (() => void) | null }>({ running: false, queued: null })

  useEffect(() => {
    if (docId === null || content === null || page === undefined || block === undefined || revision === undefined) return
    let cancelled = false
    const send = () => {
      const request = preparationId !== undefined
        ? previewScanEdit(preparationId, block, content, frame)
        : box
        ? previewTextBox(docId, page, revision, frame ?? box, content)
        : frame
          ? previewTextLayout(docId, page, block, revision, content, frame)
          : previewTextLayout(docId, page, block, revision, content)
      flight.current.running = true
      void latest(request).then((preview) => {
        if (!cancelled && preview !== null) setResult({ docId, page, block, revision, box, preparationId, frame, content, preview })
      }, () => {
        // The edit command is authoritative and reports any errors if the user commits.
      }).finally(() => {
        flight.current.running = false
        const next = flight.current.queued
        flight.current.queued = null
        next?.()
      })
    }
    const run = () => {
      if (frame && flight.current.running) flight.current.queued = () => { if (!cancelled) send() }
      else send()
    }
    const timeout = window.setTimeout(run, frame ? 0 : PREVIEW_DEBOUNCE_MS)
    return () => {
      cancelled = true
      window.clearTimeout(timeout)
    }
  }, [block, box, content, docId, frame, latest, page, preparationId, revision])

  // A fresh draft or selection invalidates the old result even before the next request starts.
  // While a frame is being dragged the previous result stays visible until the next one lands.
  if (!result || result.docId !== docId || result.page !== page || result.block !== block
    || result.box !== box || result.preparationId !== preparationId || result.revision !== revision) return null
  return frame || (result.content === content && result.frame === frame) ? result.preview : null
}
