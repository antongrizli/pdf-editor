import type { KeyboardEvent } from 'react'

/** On Tab, keeps focus inside a modal `container`: past the last control wraps to the first, and back. */
export function cycleFocus(container: HTMLElement | null, e: KeyboardEvent<HTMLElement>): void {
  const items = Array.from(container?.querySelectorAll<HTMLElement>('input:not([disabled]), select:not([disabled]), button:not([disabled])') ?? []).filter((item) => !item.closest('[hidden]'))
  if (items.length === 0) return
  const first = items[0]
  const last = items[items.length - 1]
  const active = document.activeElement
  if (e.shiftKey && (active === first || !container?.contains(active))) {
    e.preventDefault()
    last.focus()
  } else if (!e.shiftKey && (active === last || !container?.contains(active))) {
    e.preventDefault()
    first.focus()
  }
}
