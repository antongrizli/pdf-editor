import { useEffect, useState } from 'react'

export const SIDEBAR_COLLAPSED_KEY = 'pdf-editor.sidebarCollapsed'

export function usePersistentFlag(key: string, initial: boolean) {
  const [value, setValue] = useState(() => {
    try {
      const stored = localStorage.getItem(key)
      if (stored === '1') return true
      if (stored === '0') return false
    } catch {
      // The sidebar still works in memory when storage is unavailable.
    }
    return initial
  })

  useEffect(() => {
    try {
      localStorage.setItem(key, value ? '1' : '0')
    } catch {
      // Storage is optional.
    }
  }, [key, value])

  return [value, setValue] as const
}
