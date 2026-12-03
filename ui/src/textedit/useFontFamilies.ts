import { useEffect, useState } from 'react'
import { listFontFamilies } from '../api/ipc'

const bundledFamilies = ['Noto Sans', 'Noto Sans Mono', 'Noto Serif']
let result: string[] | undefined
let request: Promise<string[]> | undefined

function getFamilies(): Promise<string[]> {
  request ??= Promise.resolve()
    .then(listFontFamilies)
    .then((families) => (result = Array.from(new Set([...families, ...bundledFamilies]))))
    .catch(() => (result = bundledFamilies))
  return request
}

export function useFontFamilies(enabled = true): string[] {
  const [families, setFamilies] = useState(() => result ?? bundledFamilies)
  useEffect(() => {
    if (!enabled) return
    let mounted = true
    void getFamilies().then((families) => {
      if (mounted) setFamilies(families)
    })
    return () => { mounted = false }
  }, [enabled])
  return families
}
