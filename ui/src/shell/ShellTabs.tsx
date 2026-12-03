import type { KeyboardEvent, ReactNode } from 'react'
import { nextEnabledTab, SHELL_TABS } from './tabs'
import type { ShellTab, ShellTabId } from './tabs'

interface Props {
  active: ShellTabId
  onSelect(tab: ShellTabId): void
  tabs?: readonly ShellTab[]
  children: ReactNode
}

export default function ShellTabs({ active, onSelect, tabs = SHELL_TABS, children }: Props) {
  function navigate(event: KeyboardEvent<HTMLDivElement>) {
    let move: 1 | -1 | 'first' | 'last'
    switch (event.key) {
      case 'ArrowLeft': move = -1; break
      case 'ArrowRight': move = 1; break
      case 'Home': move = 'first'; break
      case 'End': move = 'last'; break
      default: return
    }
    event.preventDefault()
    const next = nextEnabledTab(tabs, active, move)
    onSelect(next)
    event.currentTarget.querySelector<HTMLButtonElement>(`#shell-tab-${next}`)?.focus()
  }

  return (
    <>
      <div data-text-toolbar className="shell-tabs" role="tablist" aria-label="Tools" onKeyDown={navigate}>
        {tabs.map((tab) => {
          const id = `shell-tab-${tab.id}`
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              id={id}
              aria-selected={active === tab.id}
              aria-controls="shell-panel"
              aria-disabled={tab.disabled}
              aria-labelledby={`${id}-label`}
              aria-describedby={tab.hint ? `${id}-hint` : undefined}
              tabIndex={active === tab.id ? 0 : -1}
              onClick={() => { if (!tab.disabled) onSelect(tab.id) }}
            >
              <span id={`${id}-label`}>{tab.label}</span>
              {tab.hint && <span id={`${id}-hint`} className="shell-tab-hint">{tab.hint}</span>}
            </button>
          )
        })}
      </div>
      <div role="tabpanel" id="shell-panel" aria-labelledby={`shell-tab-${active}`}>{children}</div>
    </>
  )
}
