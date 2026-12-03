import { useEffect, useRef, useState } from 'react'
import { getTextBlocks } from '../api/ipc'
import type { DocInfo, TextBlock } from '../api/types'

const EMPTY: ReadonlyMap<number, TextBlock[]> = new Map()

export function useTextBlocks(
  doc: DocInfo | null,
  page: number,
  enabled: boolean,
  onError: (error: unknown) => void,
): ReadonlyMap<number, TextBlock[]> {
  const id = doc?.id
  const revision = doc?.revision
  const pageCount = doc?.pages.length ?? 0
  const key = id === undefined ? null : `${id}:${revision}`
  const requests = useRef<{ key: string; pages: Map<number, Promise<TextBlock[]>> }>()
  const [result, setResult] = useState<{ key: string; pages: Map<number, TextBlock[]> }>()

  useEffect(() => {
    if (!enabled || id === undefined || key === null) return
    if (requests.current?.key !== key) requests.current = { key, pages: new Map() }
    const pending = requests.current.pages
    let cancelled = false
    for (let index = Math.max(0, page - 1); index <= Math.min(pageCount - 1, page + 1); index++) {
      let request = pending.get(index)
      if (!request) {
        request = getTextBlocks(id, index).catch((error: unknown) => {
          pending.delete(index)
          throw error
        })
        pending.set(index, request)
      }
      void request.then((blocks) => {
        if (cancelled || blocks.some((block) => block.revision !== revision || block.page !== index)) return
        setResult((previous) => {
          if (previous?.key === key && previous.pages.get(index) === blocks) return previous
          const pages = new Map(previous?.key === key ? previous.pages : undefined)
          pages.set(index, blocks)
          return { key, pages }
        })
      }, (error: unknown) => {
        if (!cancelled) onError(error)
      })
    }
    return () => { cancelled = true }
  }, [enabled, id, key, onError, page, pageCount, revision])

  return enabled && result?.key === key ? result.pages : EMPTY
}
