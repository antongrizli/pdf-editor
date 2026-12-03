import { useCallback, useLayoutEffect, useRef, useState } from 'react'
import { commitSearchable, prepareSearchable } from '../api/ipc'
import type { OcrProgress, OcrRecognitionLevel } from '../api/types'
import { describeError, isCoreError } from '../errors'
import { useOcrCancellation } from './useOcrCancellation'
import type { ApplyTextEdit } from '../textedit/useTextEditing'

export type SearchableStatus =
  | { kind: 'idle' | 'cancelled' | 'empty' | 'stale' | 'committing' }
  | { kind: 'running'; progress?: OcrProgress }
  | { kind: 'complete'; pages: number; skipped: number }
  | { kind: 'error'; message: string }

interface Source {
  docId: number | null
  revision: number | undefined
  sourceVersion: number
}

interface Props extends Source {
  applyEdit: ApplyTextEdit
  sharedCancellation?: ReturnType<typeof useOcrCancellation>
}

interface Run {
  doc: number
  committing: boolean
}

export function useSearchable({ docId, revision, sourceVersion, applyEdit, sharedCancellation }: Props) {
  const [status, setStatus] = useState<SearchableStatus>({ kind: 'idle' })
  const run = useRef<Run>()
  const previous = useRef<Source>({ docId, revision, sourceVersion })
  const localCancellation = useOcrCancellation()
  const { cancel: cancelJob, wait } = sharedCancellation ?? localCancellation
  const apply = useRef(applyEdit)
  useLayoutEffect(() => { apply.current = applyEdit }, [applyEdit])

  const release = useCallback((active: Run) => {
    run.current = undefined
    cancelJob(active.doc)
  }, [cancelJob])

  useLayoutEffect(() => {
    const old = previous.current
    previous.current = { docId, revision, sourceVersion }
    if (old.docId !== docId) {
      if (run.current) release(run.current)
      setStatus({ kind: 'idle' })
    } else if (run.current && !run.current.committing &&
      (old.revision !== revision || old.sourceVersion !== sourceVersion)) {
      release(run.current)
      setStatus({ kind: 'stale' })
    }
  }, [docId, release, revision, sourceVersion])

  useLayoutEffect(() => () => {
    if (run.current) release(run.current)
  }, [release])

  async function start(pages: number[], languages: string[] = [], level: OcrRecognitionLevel = 'accurate', maxDpi?: number) {
    if (run.current || docId === null || revision === undefined || !pages.length) return
    const active = { doc: docId, committing: false }
    run.current = active
    setStatus({ kind: 'running' })
    try {
      await wait()
      if (run.current !== active) return
      const prepared = await prepareSearchable(docId, revision, pages, languages, (progress) => {
        if (run.current === active) setStatus({ kind: 'running', progress })
      }, level, maxDpi)
      if (run.current !== active) return
      if (!prepared.recognizedPages) {
        setStatus({ kind: 'empty' })
        return
      }
      active.committing = true
      setStatus({ kind: 'committing' })
      let failure: unknown
      const next = await apply.current(() => commitSearchable(prepared.preparationId), (error) => {
        failure = error
        return true
      })
      if (run.current !== active) return
      if (next) setStatus({ kind: 'complete', pages: prepared.recognizedPages, skipped: prepared.skippedPages })
      else if (failure) throw failure
      else {
        release(active)
        setStatus({ kind: 'stale' })
      }
    } catch (error) {
      if (run.current !== active) return
      if (isCoreError(error) && error.kind === 'Cancelled') setStatus({ kind: 'cancelled' })
      else if (isCoreError(error) && error.kind === 'Stale') setStatus({ kind: 'stale' })
      else setStatus({ kind: 'error', message: isCoreError(error) ? describeError(error) : String(error) })
    } finally {
      if (run.current === active) run.current = undefined
    }
  }

  function cancel() {
    if (!run.current || run.current.committing) return
    release(run.current)
    setStatus({ kind: 'cancelled' })
  }

  return { status, start, cancel }
}
