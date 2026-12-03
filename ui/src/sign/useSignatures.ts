import { useCallback, useEffect, useRef, useState } from 'react'
import { deleteSignature, listSignatures, saveSignature } from '../api/ipc'
import type { Signature, SignatureKind } from '../api/types'

/** The personal signature library: list on mount, save, delete. Errors never throw to the caller. */
export function useSignatures({ onError, enabled = true }: { onError?(error: unknown): void; enabled?: boolean } = {}) {
  const [signatures, setSignatures] = useState<Signature[]>([])
  const [warnings, setWarnings] = useState<string[]>([])
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<unknown>(null)

  const onErrorRef = useRef(onError)
  useEffect(() => { onErrorRef.current = onError })
  // Ids removed and signatures saved while the first list was still loading.
  const removedEarly = useRef(new Set<string>())

  const fail = useCallback((e: unknown) => {
    setError(e)
    onErrorRef.current?.(e)
  }, [])

  useEffect(() => {
    if (!enabled) return
    let stale = false
    listSignatures().then(
      (lib) => {
        if (stale) return
        // Merge rather than overwrite: a save or remove may have finished before the list did.
        setSignatures((local) => [
          ...lib.signatures.filter((s) => !removedEarly.current.has(s.id) && !local.some((l) => l.id === s.id)),
          ...local,
        ])
        setWarnings(lib.warnings)
        setLoading(false)
      },
      (e) => {
        if (stale) return
        setLoading(false)
        fail(e)
      },
    )
    return () => { stale = true }
  }, [enabled, fail])

  const save = useCallback(async (name: string, kind: SignatureKind, bytes: Uint8Array | number[]) => {
    try {
      const saved = await saveSignature(name, kind, bytes)
      setSignatures((all) => [...all, saved])
      setError(null)
      return saved
    } catch (e) {
      fail(e)
      return null
    }
  }, [fail])

  const remove = useCallback(async (id: string) => {
    try {
      await deleteSignature(id)
      removedEarly.current.add(id)
      setSignatures((all) => all.filter((s) => s.id !== id))
      setError(null)
      return true
    } catch (e) {
      fail(e)
      return false
    }
  }, [fail])

  return { signatures, warnings, loading, error, save, remove }
}
