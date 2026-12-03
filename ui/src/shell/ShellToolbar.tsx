import { useLayoutEffect, useRef, useState } from 'react'
import type { KeyboardEvent, ReactNode } from 'react'
import MenuPopup from '../viewer/MenuPopup'
import Icon from './icons'
import type { IconName } from './icons'
import { collapseGroups, TOOLBAR_GAP_PX } from './overflow'

export interface ToolbarAction {
  id: string
  label: string
  icon: IconName
  onClick(anchor?: HTMLButtonElement): void
  disabled?: boolean
  pressed?: boolean
  title?: string
  menuOpen?: boolean
}

export interface ToolbarGroup {
  id: string
  label: string
  actions: ToolbarAction[]
  controls?: ReactNode
  /** Pressing in this group keeps an open text block (`data-text-toolbar`) instead of committing it. */
  textToolbar?: boolean
}

interface Props {
  label: string
  groups: ToolbarGroup[]
  children?: ReactNode
  iconTools?: boolean
}

const OVERFLOW_ID = '__overflow'

export default function ShellToolbar({ label, groups, children, iconTools = false }: Props) {
  const toolbar = useRef<HTMLDivElement>(null)
  const measure = useRef<HTMLDivElement>(null)
  const [sizes, setSizes] = useState<{ available: number; widths: number[] }>()
  const [focused, setFocused] = useState<string>()
  const [popup, setPopup] = useState<{ x: number; y: number; anchor: HTMLButtonElement }>()
  const groupLayout = JSON.stringify(groups.map((group) => [
    group.id,
    !!group.controls,
    group.actions.map((action) => [action.id, action.label]),
  ]))

  useLayoutEffect(() => {
    const root = toolbar.current
    const row = measure.current
    if (!root || !row || typeof ResizeObserver === 'undefined') return
    const nodes = Array.from(row.children)
    let available = Infinity
    const observer = new ResizeObserver((entries) => {
      const rootEntry = entries.find((entry) => entry.target === root)
      if (rootEntry && available !== rootEntry.contentRect.width) {
        available = rootEntry.contentRect.width
        setPopup(undefined)
      }
      setSizes({ available, widths: nodes.map((node) => node.getBoundingClientRect().width) })
    })
    observer.observe(root)
    for (const node of nodes) observer.observe(node)
    return () => observer.disconnect()
  }, [groupLayout])

  const collapsed = !iconTools && sizes?.widths.length === groups.length
    ? collapseGroups(sizes.widths, sizes.available - (children ? TOOLBAR_GAP_PX : 0))
    : []
  const hiddenGroups = groups.filter((_, i) => collapsed[i])
  const hidden = hiddenGroups.flatMap((group) => group.actions)
  const hasControls = hiddenGroups.some((group) => group.controls)
  const hasOverflow = hidden.length > 0 || hasControls
  const overflowKeepsText = hiddenGroups.some((group) => group.textToolbar)
  const shown = groups.filter((_, i) => !collapsed[i])
  const enabledIds = shown.flatMap((group) => group.actions.filter((action) => !action.disabled).map(({ id }) => id))
  if (hasOverflow) enabledIds.push(OVERFLOW_ID)
  const tabStop = focused && enabledIds.includes(focused) ? focused : enabledIds[0]

  function moveFocus(event: KeyboardEvent<HTMLDivElement>) {
    if (!(event.target instanceof HTMLButtonElement) || !event.target.hasAttribute('data-roving')) return
    const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[data-roving]:not(:disabled)'))
    const index = buttons.indexOf(event.target)
    if (index < 0) return
    let next: number
    switch (event.key) {
      case 'ArrowLeft': next = (index + buttons.length - 1) % buttons.length; break
      case 'ArrowRight': next = (index + 1) % buttons.length; break
      case 'Home': next = 0; break
      case 'End': next = buttons.length - 1; break
      default: return
    }
    event.preventDefault()
    buttons[next]?.focus()
  }

  function renderGroup(group: ToolbarGroup, measuring: boolean) {
    return (
      <div
        key={group.id}
        className="shell-toolbar-group"
        role={measuring ? undefined : 'group'}
        aria-label={measuring ? undefined : group.label}
        data-measure-group={measuring ? group.id : undefined}
        data-text-toolbar={group.textToolbar && !measuring ? '' : undefined}
      >
        {group.actions.map((action) => (
          <button
            key={action.id}
            type="button"
            className="shell-btn"
            title={action.title ?? action.label}
            aria-label={iconTools ? action.label : undefined}
            disabled={action.disabled}
            aria-pressed={action.pressed}
            aria-haspopup={action.menuOpen !== undefined ? 'menu' : undefined}
            aria-expanded={action.menuOpen}
            data-roving={measuring ? undefined : ''}
            tabIndex={!measuring && tabStop === action.id ? 0 : -1}
            onFocus={measuring ? undefined : () => setFocused(action.id)}
            onClick={measuring ? undefined : (event) => action.onClick(event.currentTarget)}
          >
            <Icon name={action.icon} />
            {!iconTools && <span>{action.label}</span>}
          </button>
        ))}
        {group.controls}
      </div>
    )
  }

  return (
    <>
      <div ref={toolbar} className={`shell-toolbar${iconTools ? ' shell-toolbar-icons' : ''}`} role="toolbar" aria-label={label} onKeyDown={moveFocus}>
        {shown.map((group) => renderGroup(group, false))}
        {hasOverflow && (
          <button
            type="button"
            className="shell-overflow icon-btn"
            aria-label="More actions"
            aria-haspopup={hasControls ? 'dialog' : 'menu'}
            aria-expanded={!!popup}
            data-text-toolbar={overflowKeepsText ? '' : undefined}
            data-roving=""
            tabIndex={tabStop === OVERFLOW_ID ? 0 : -1}
            onFocus={() => setFocused(OVERFLOW_ID)}
            onClick={(event) => {
              const anchor = event.currentTarget
              const { left, bottom } = anchor.getBoundingClientRect()
              setPopup((open) => open ? undefined : { x: left, y: bottom, anchor })
            }}
          >
            <Icon name="ellipsis" />
          </button>
        )}
        {children && <div className="shell-toolbar-slot">{children}</div>}
      </div>
      {!iconTools && <div ref={measure} className="shell-toolbar-measure" aria-hidden="true">
        {groups.map((group) => renderGroup(group, true))}
      </div>}
      {popup && hasOverflow && (
        <MenuPopup
          {...popup}
          label="More actions"
          items={hidden}
          onSelect={(id) => hidden.find((action) => action.id === id)?.onClick()}
          onClose={() => setPopup(undefined)}
          controls={hasControls ? <div className="shell-overflow-controls">
            {hiddenGroups.map(({ id, controls }) => controls && <div key={id}>{controls}</div>)}
          </div> : undefined}
        />
      )}
    </>
  )
}
