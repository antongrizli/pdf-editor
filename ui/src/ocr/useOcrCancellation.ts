import { useCallback, useRef } from 'react'
import { cancelSearchable } from '../api/ipc'
import type { DocId } from '../api/types'

/** Both recognition tools share the native OCR job slot for this window. */
export function useOcrCancellation() {
  const pending = useRef(Promise.resolve())
  const cancel = useCallback((doc: DocId) => {
    pending.current = cancelSearchable(doc).catch(() => undefined)
  }, [])
  const wait = useCallback(() => pending.current, [])
  return { cancel, wait }
}
