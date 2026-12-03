import { useEffect, useRef, useState } from 'react'
import { getTextTables } from '../api/ipc'
import type { DocInfo, TextTable } from '../api/types'

const EMPTY: ReadonlyMap<number, TextTable[]> = new Map()

/**
 * The text tables of the current and neighbouring pages. They only decorate the page and size
 * the cells, so a failed request is ignored rather than reported.
 */
export function useTextTables(
  doc: DocInfo | null,
  page: number,
  enabled: boolean,
): ReadonlyMap<number, TextTable[]> {
  const id = doc?.id
  const revision = doc?.revision
  const pageCount = doc?.pages.length ?? 0
  const key = id === undefined ? null : `${id}:${revision}`
  const requests = useRef<{ key: string; pages: Map<number, Promise<TextTable[] | null>> }>()
  const [result, setResult] = useState<{ key: string; pages: Map<number, TextTable[]> }>()

  useEffect(() => {
    if (!enabled || id === undefined || key === null) return
    if (requests.current?.key !== key) requests.current = { key, pages: new Map() }
    const pending = requests.current.pages
    let cancelled = false
    for (let index = Math.max(0, page - 1); index <= Math.min(pageCount - 1, page + 1); index++) {
      let request = pending.get(index)
      if (!request) {
        request = getTextTables(id, index).catch(() => {
          pending.delete(index)
          return null
        })
        pending.set(index, request)
      }
      void request.then((tables) => {
        if (cancelled || tables === null || tables.some((table) => table.revision !== revision || table.page !== index)) return
        setResult((previous) => {
          if (previous?.key === key && previous.pages.get(index) === tables) return previous
          const pages = new Map(previous?.key === key ? previous.pages : undefined)
          pages.set(index, tables)
          return { key, pages }
        })
      })
    }
    return () => { cancelled = true }
  }, [enabled, id, key, page, pageCount, revision])

  return enabled && result?.key === key ? result.pages : EMPTY
}
