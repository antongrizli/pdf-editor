import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { KeyboardEvent, ReactNode } from 'react'

export interface MenuPopupItem {
  id: string
  label: string
  disabled?: boolean
}

interface Props {
  x: number
  y: number
  label: string
  items: MenuPopupItem[]
  anchor?: HTMLElement
  scrollable?: boolean
  onSelect(id: string): void
  onClose(): void
  controls?: ReactNode
}

/** Popup menu positioned in viewport coordinates. */
export default function MenuPopup({ x, y, label, items, anchor, onSelect, onClose, controls, scrollable }: Props) {
  const menuRef = useRef<HTMLDivElement>(null)
  const [pos, setPos] = useState({ left: x, top: y })
  const closeRef = useRef(onClose)
  useEffect(() => {
    closeRef.current = onClose
  }, [onClose])

  // Keep the menu inside the viewport.
  useLayoutEffect(() => {
    const r = menuRef.current?.getBoundingClientRect()
    const w = r?.width ?? 0
    const h = r?.height ?? 0
    setPos({
      left: Math.max(0, Math.min(x, window.innerWidth - w)),
      top: Math.max(0, Math.min(y, window.innerHeight - h)),
    })
  }, [x, y, items.length])

  // Focus the first item on open; give focus back on close.
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null
    const first = menuRef.current?.querySelector<HTMLElement>('button:not(:disabled), input:not(:disabled), select:not(:disabled)')
    const target = first ?? menuRef.current
    target?.focus()
    return () => previous?.focus?.()
  }, [])

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node
      if (!menuRef.current?.contains(target) && !anchor?.contains(target)) closeRef.current()
    }
    const onBlur = () => closeRef.current()
    document.addEventListener('mousedown', onDown, true)
    window.addEventListener('blur', onBlur)
    return () => {
      document.removeEventListener('mousedown', onDown, true)
      window.removeEventListener('blur', onBlur)
    }
  }, [anchor])

  const onKeyDown = (e: KeyboardEvent) => {
    if (controls) {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        onClose()
      }
      return
    }
    const items = Array.from(menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not(:disabled)') ?? [])
    const i = items.indexOf(document.activeElement as HTMLElement)
    const focus = (n: number) => items[(n + items.length) % items.length]?.focus()
    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault()
        return focus(i + 1)
      case 'ArrowUp':
        e.preventDefault()
        return focus(i < 0 ? -1 : i - 1)
      case 'Home':
        e.preventDefault()
        return focus(0)
      case 'End':
        e.preventDefault()
        return focus(-1)
      case 'Escape':
      case 'Tab':
        e.preventDefault()
        e.stopPropagation()
        return onClose()
    }
  }

  return (
    <div
      ref={menuRef}
      className={scrollable ? 'menu-popup menu-popup-scrollable' : 'menu-popup'}
      role={controls ? 'dialog' : 'menu'}
      data-text-toolbar={controls ? '' : undefined}
      aria-label={label}
      tabIndex={-1}
      style={{ left: pos.left, top: pos.top }}
      onKeyDown={onKeyDown}
      onContextMenu={(e) => e.preventDefault()}
    >
      {items.map(({ id, label, disabled }) => (
        <button
          key={id}
          type="button"
          role={controls ? undefined : 'menuitem'}
          className={controls ? 'popup-action' : undefined}
          tabIndex={controls ? undefined : -1}
          disabled={disabled}
          onClick={() => {
            onSelect(id)
            onClose()
          }}
        >
          {label}
        </button>
      ))}
      {controls}
    </div>
  )
}
