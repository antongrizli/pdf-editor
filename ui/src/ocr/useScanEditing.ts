import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { prepareScanEdit } from '../api/ipc'
import type { DocId, ScanEditPreparation } from '../api/types'
import { describeError, isCoreError } from '../errors'
import { useOcrCancellation } from './useOcrCancellation'
import type { SearchableStatus } from './useSearchable'

export interface ScanEditSource {
  doc: DocId
  revision: number
  page: number
  sourceVersion: number
}

type ScanStatus = SearchableStatus | { kind: 'ready'; prepared: ScanEditPreparation }
const IDLE = { kind: 'idle' } as const

export function useScanEditing(source: ScanEditSource | undefined, sharedCancellation?: ReturnType<typeof useOcrCancellation>, autoStart = false) {
  const [state, setState] = useState<{ source: ScanEditSource; status: ScanStatus }>()
  const run = useRef<{ source: ScanEditSource; preparing: boolean }>()
  const localCancellation = useOcrCancellation()
  const { cancel: cancelJob, wait } = sharedCancellation ?? localCancellation

  const release = useCallback(() => {
    const active = run.current
    if (!active) return
    run.current = undefined
    cancelJob(active.source.doc)
  }, [cancelJob])

  useLayoutEffect(() => release, [source, release])

  const start = useCallback(async (languages: string[] = []) => {
    if (run.current || !source) return
    const active = { source, preparing: true }
    const update = (status: ScanStatus) => setState({ source, status })
    run.current = active
    update({ kind: 'running' })
    try {
      await wait()
      if (run.current !== active) return
      const prepared = await prepareScanEdit(source.doc, source.revision, source.page, languages, (progress) => {
        if (run.current === active && active.preparing) update({ kind: 'running', progress })
      })
      if (run.current !== active) return
      active.preparing = false
      if (prepared.lines.length) {
        update({ kind: 'ready', prepared })
      } else {
        release()
        update({ kind: 'empty' })
      }
    } catch (error) {
      if (run.current !== active) return
      run.current = undefined
      if (isCoreError(error) && error.kind === 'Cancelled') update({ kind: 'cancelled' })
      else if (isCoreError(error) && error.kind === 'Stale') update({ kind: 'stale' })
      else update({ kind: 'error', message: isCoreError(error) ? describeError(error) : String(error) })
    }
  }, [source, wait, release])

  useEffect(() => {
    if (autoStart) void start()
  }, [autoStart, start])

  function cancel() {
    release()
    if (source) setState({ source, status: { kind: 'cancelled' } })
  }

  const current = state?.source === source ? state?.status ?? IDLE : IDLE
  return {
    status: current.kind === 'ready' ? IDLE : current,
    prepared: current.kind === 'ready' ? current.prepared : undefined,
    start,
    cancel,
    release,
  }
}
