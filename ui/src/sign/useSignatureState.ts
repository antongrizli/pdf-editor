import { useEffect, useMemo, useState } from 'react'
import { getSignatureState } from '../api/ipc'
import type { SignatureState } from '../api/types'

const unknown: SignatureState = { kind: 'unreadable' }
const unsigned: SignatureState = { kind: 'none' }

export function useSignatureState(doc: number | null, hasPath: boolean, savedVersion: number) {
  const source = useMemo(() => ({ doc, hasPath, savedVersion }), [doc, hasPath, savedVersion])
  const [resolved, setResolved] = useState<{ source: typeof source; state: SignatureState }>()
  useEffect(() => {
    if (source.doc === null || !source.hasPath) return
    let active = true
    void getSignatureState(source.doc).then(
      (state) => { if (active) setResolved({ source, state: state ?? unknown }) },
      () => { if (active) setResolved({ source, state: unknown }) },
    )
    return () => { active = false }
  }, [source])
  return !hasPath ? unsigned : resolved?.source === source ? resolved.state : undefined
}
