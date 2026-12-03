import { useState } from 'react'

export type ShellTabId = 'file' | 'edit' | 'pages' | 'compress' | 'settings'

export interface ShellTab {
  id: ShellTabId
  label: string
  disabled?: boolean
  hint?: string
}

export const SHELL_TABS: readonly ShellTab[] = [
  { id: 'file', label: 'File' },
  { id: 'edit', label: 'Edit' },
  { id: 'pages', label: 'Pages' },
  { id: 'compress', label: 'Compress' },
  { id: 'settings', label: 'Settings' },
]

export function nextEnabledTab(
  tabs: readonly ShellTab[],
  current: ShellTabId,
  move: 1 | -1 | 'first' | 'last',
): ShellTabId {
  const enabled = tabs.filter((tab) => !tab.disabled)
  if (!enabled.length) return current
  if (move === 'first') return enabled[0].id
  if (move === 'last') return enabled[enabled.length - 1].id
  const index = enabled.findIndex((tab) => tab.id === current)
  if (index === -1) return enabled[move === 1 ? 0 : enabled.length - 1].id
  return enabled[(index + move + enabled.length) % enabled.length].id
}

export function useShellTab(
  initial: ShellTabId = 'file',
  tabs: readonly ShellTab[] = SHELL_TABS,
): [ShellTabId, (next: ShellTabId) => void] {
  const [active, setActive] = useState(() =>
    tabs.some((tab) => tab.id === initial && !tab.disabled) ? initial : nextEnabledTab(tabs, initial, 'first'),
  )
  return [active, (next) => {
    if (tabs.some((tab) => tab.id === next && !tab.disabled)) setActive(next)
  }]
}
