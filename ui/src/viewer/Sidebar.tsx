import type { ReactNode } from 'react'

type Tab = 'pages' | 'outline'

interface Props {
  collapsed?: boolean
  tab: Tab
  onTab(t: Tab): void
  pages: ReactNode
  outline: ReactNode
}

const TABS: { id: Tab; label: string }[] = [
  { id: 'pages', label: 'Pages' },
  { id: 'outline', label: 'Outline' },
]

/** Left sidebar: Pages / Outline tabs. Both contents stay mounted so thumbnails keep their state. */
export default function Sidebar({ collapsed = false, tab, onTab, pages, outline }: Props) {
  return (
    <div className="sidebar" id="sidebar" hidden={collapsed}>
      <div role="tablist" aria-label="Sidebar" className="sidebar-tabs">
        {TABS.map((t) => (
          <button
            key={t.id}
            type="button"
            role="tab"
            id={`sidebar-tab-${t.id}`}
            aria-selected={tab === t.id}
            aria-controls="sidebar-panel"
            tabIndex={tab === t.id ? 0 : -1}
            onClick={() => onTab(t.id)}
            onKeyDown={(e) => {
              if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
                e.preventDefault()
                const next = tab === 'pages' ? 'outline' : 'pages'
                onTab(next)
                document.getElementById(`sidebar-tab-${next}`)?.focus()
              }
            }}
          >
            {t.label}
          </button>
        ))}
      </div>
      <div role="tabpanel" id="sidebar-panel" aria-labelledby={`sidebar-tab-${tab}`} className="sidebar-panel">
        <div hidden={tab !== 'pages'} className="sidebar-pane">
          {pages}
        </div>
        <div hidden={tab !== 'outline'} className="sidebar-pane">
          {outline}
        </div>
      </div>
    </div>
  )
}
