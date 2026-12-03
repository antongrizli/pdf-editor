import { useCallback, useEffect, useRef } from 'react'

/**
 * Returns `guard(promise)`, which resolves to the promise's value only if it is
 * still the most recent request for the current key (doc id); otherwise null.
 */
export function useLatestSearch<T>(key: number | null): (p: Promise<T>) => Promise<T | null> {
  const token = useRef(0)
  useEffect(() => {
    token.current += 1 // doc changed: invalidate everything in flight
  }, [key])
  return useCallback(async (p: Promise<T>) => {
    const mine = ++token.current
    try {
      const value = await p
      return mine === token.current ? value : null
    } catch (e) {
      if (mine !== token.current) return null // stale failure: ignore
      throw e
    }
  }, [])
}
