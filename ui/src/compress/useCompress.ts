import { useEffect, useRef, useState } from 'react'
import { cancelCompress, closeCompressPreview, compressPreview } from '../api/ipc'
import type { CompressPreview, CompressProgress, DocInfo, Target } from '../api/types'
import { isCoreError } from '../errors'
import { maxBytes, MB_MAX, MB_MIN, PERCENT_MAX, PERCENT_MIN } from './size'

const DEBOUNCE_MS = 500
const idle = { running: false, progress: null, result: null, stale: false, error: null }

interface RunState {
  docId: number | undefined
  sourceKey: string
  kind: Target['kind']
  value: number | null
  smallerCopy: boolean
  running: boolean
  progress: CompressProgress | null
  result: CompressPreview | null
  stale: boolean
  error: unknown
}

export function useCompress({ doc, active, sourceVersion = 0, onError }: {
  doc: DocInfo | null
  active: boolean
  sourceVersion?: number
  onError?(error: unknown): void
}) {
  const [mode, setMode] = useState<'percent' | 'maxSize'>('percent')
  const [percent, setPercent] = useState(50)
  const [mb, setMb] = useState(5)
  const stop = useRef<() => void>()
  const cleanupPending = useRef<Promise<void>>(Promise.resolve())

  const docId = active ? doc?.id : undefined
  const revision = doc?.revision
  const sourceKey = JSON.stringify([revision, doc?.dirty, doc?.path, sourceVersion])
  const kind = mode === 'percent' ? 'percent' : 'maxBytes'
  const value = mode === 'percent'
    ? (Number.isInteger(percent) && percent >= PERCENT_MIN && percent <= PERCENT_MAX ? percent : null)
    : (mb >= MB_MIN && mb <= MB_MAX ? maxBytes(mb) : null)
  const [run, setRun] = useState<RunState>({ docId, sourceKey, kind, value, smallerCopy: false, ...idle })
  const { smallerCopy } = run

  if (run.docId !== docId || run.sourceKey !== sourceKey || run.kind !== kind || run.value !== value) {
    // Invalidate Save in the same render that sees a source or target change.
    const sameDocument = docId !== undefined && docId === run.docId
    const stale = sameDocument && value !== null && (
      run.stale || (sourceKey !== run.sourceKey && (run.result !== null || run.running))
    )
    setRun({ docId, sourceKey, kind, value, smallerCopy: false, ...idle, stale })
  }

  useEffect(() => {
    if (docId === undefined) return
    return () => {
      const cleanup = Promise.allSettled([cancelCompress(docId), closeCompressPreview(docId)])
      cleanupPending.current = Promise.allSettled([cleanupPending.current, cleanup]).then(() => undefined)
    }
  }, [docId])

  useEffect(() => {
    if (docId === undefined || value === null) return
    const requestDocId = docId
    const target: Target = { kind, value }
    let stopped = false
    let running = false
    let timer = window.setTimeout(runPreview, DEBOUNCE_MS)

    function dispose() {
      stopped = true
      window.clearTimeout(timer)
    }

    function update(changes: Partial<RunState>) {
      setRun((previous) => {
        if (previous.docId !== requestDocId || previous.sourceKey !== sourceKey
          || previous.kind !== kind || previous.value !== value
          || previous.smallerCopy !== smallerCopy) return previous
        return { ...previous, ...changes }
      })
    }

    function retryStale() {
      update({ ...idle, stale: true, smallerCopy: false })
      if (!smallerCopy) timer = window.setTimeout(runPreview, DEBOUNCE_MS)
    }

    async function runPreview() {
      try {
        await cleanupPending.current
        if (stopped) return
        await cancelCompress(requestDocId)
        if (stopped) return
        running = true
        update({ running: true, progress: null, error: null })
        const onProgress = (progress: CompressProgress) => {
          if (!stopped && running) update({ progress })
        }
        const result = await (smallerCopy
          ? compressPreview(requestDocId, target, onProgress, true)
          : compressPreview(requestDocId, target, onProgress))
        if (stopped) return
        if (result.sourceRevision !== revision) {
          retryStale()
        } else {
          update({ ...idle, result })
        }
      } catch (error) {
        if (stopped) return
        const kind = isCoreError(error) ? error.kind : null
        if (kind === 'Stale') {
          retryStale()
          return
        }
        const cancelled = kind === 'Cancelled'
        update({ ...idle, error: cancelled ? null : error })
        if (!cancelled) onError?.(error)
      } finally {
        running = false
      }
    }

    stop.current = () => {
      dispose()
      running = false
      cleanupPending.current = cancelCompress(docId).catch(() => undefined)
      update(idle)
    }

    return () => {
      dispose()
      if (running) {
        const cancellation = cancelCompress(docId).catch(() => undefined)
        cleanupPending.current = Promise.allSettled([cleanupPending.current, cancellation]).then(() => undefined)
      }
      stop.current = undefined
    }
  }, [docId, sourceKey, revision, kind, value, smallerCopy, onError])

  const canTrySmallerCopy = kind === 'maxBytes' && !smallerCopy
    && !run.running && !run.stale && run.result?.targetMet === false

  return {
    smallerCopy, canTrySmallerCopy,
    trySmallerCopy: () => {
      if (canTrySmallerCopy) setRun({ ...run, ...idle, smallerCopy: true })
    },
    useNormalCompression: () => {
      if (smallerCopy) setRun({ ...run, ...idle, smallerCopy: false })
    },
    mode, setMode, percent, setPercent, mb, setMb,
    running: run.running, progress: run.progress, result: run.result, stale: run.stale, error: run.error,
    cancel: () => stop.current?.(),
  }
}
