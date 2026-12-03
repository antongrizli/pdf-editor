import { useMemo, useState } from 'react'
import type { KeyboardEvent } from 'react'
import type { OutlineItem } from '../api/types'

interface Props {
  items: OutlineItem[]
  onNavigate(page: number): void
}

interface Row {
  key: string
  item: OutlineItem
  level: number
  parent: string | null
  expandable: boolean
}

const CHUNK = 500
const MAX_INDENT_LEVELS = 8

export default function Outline({ items, onNavigate }: Props) {
  // Keys are index paths ("0.2.1"). Top-level items start expanded, deeper ones collapsed.
  const [toggled, setToggled] = useState<Set<string>>(new Set())
  const [limit, setLimit] = useState(CHUNK)
  const [active, setActive] = useState<string | null>(null)

  const isOpen = (key: string, level: number) => (level === 1) !== toggled.has(key)

  const rows = useMemo(() => {
    const out: Row[] = []
    const walk = (list: OutlineItem[], level: number, parent: string | null, prefix: string) => {
      list.forEach((item, i) => {
        const key = prefix === '' ? `${i}` : `${prefix}.${i}`
        const expandable = item.children.length > 0
        out.push({ key, item, level, parent, expandable })
        if (expandable && ((level === 1) !== toggled.has(key))) walk(item.children, level + 1, key, key)
      })
    }
    walk(items, 1, null, '')
    return out
  }, [items, toggled])

  if (items.length === 0) return <p className="outline-empty">This document has no outline.</p>

  const shown = rows.slice(0, limit)
  const focusKey = active !== null && shown.some((r) => r.key === active) ? active : (shown[0]?.key ?? null)

  const toggle = (key: string) =>
    setToggled((s) => {
      const n = new Set(s)
      if (n.has(key)) n.delete(key)
      else n.add(key)
      return n
    })

  const focusRow = (key: string | undefined) => {
    if (key === undefined) return
    setActive(key)
    document.getElementById(`outline-${key}`)?.focus()
  }

  const activate = (r: Row) => {
    if (r.item.page !== null) onNavigate(r.item.page)
  }

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>, r: Row, idx: number) => {
    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault()
        return focusRow(shown[idx + 1]?.key)
      case 'ArrowUp':
        e.preventDefault()
        return focusRow(shown[idx - 1]?.key)
      case 'Home':
        e.preventDefault()
        return focusRow(shown[0]?.key)
      case 'End':
        e.preventDefault()
        return focusRow(shown[shown.length - 1]?.key)
      case 'ArrowRight':
        e.preventDefault()
        if (r.expandable && !isOpen(r.key, r.level)) toggle(r.key)
        else if (r.expandable) focusRow(shown[idx + 1]?.key)
        return
      case 'ArrowLeft':
        e.preventDefault()
        if (r.expandable && isOpen(r.key, r.level)) toggle(r.key)
        else if (r.parent !== null) focusRow(r.parent)
        return
      case 'Enter':
      case ' ':
        e.preventDefault()
        return activate(r)
    }
  }

  return (
    <div role="tree" aria-label="Document outline" className="outline">
      {shown.map((r, idx) => (
        <div
          key={r.key}
          id={`outline-${r.key}`}
          role="treeitem"
          aria-level={r.level}
          aria-expanded={r.expandable ? isOpen(r.key, r.level) : undefined}
          aria-disabled={r.item.page === null ? true : undefined}
          tabIndex={r.key === focusKey ? 0 : -1}
          className="outline-item"
          style={{ paddingLeft: 4 + Math.min(r.level - 1, MAX_INDENT_LEVELS) * 12 }}
          onFocus={() => setActive(r.key)}
          onKeyDown={(e) => onKeyDown(e, r, idx)}
        >
          {r.expandable ? (
            <button
              type="button"
              className="outline-toggle"
              tabIndex={-1}
              aria-hidden="true"
              data-label={`${isOpen(r.key, r.level) ? 'Collapse' : 'Expand'} ${r.item.title}`}
              onClick={() => toggle(r.key)}
            >
              {isOpen(r.key, r.level) ? '▾' : '▸'}
            </button>
          ) : (
            <span className="outline-toggle" aria-hidden="true" />
          )}
          <span className="outline-title" onClick={() => activate(r)}>
            {r.item.title}
          </span>
        </div>
      ))}
      {rows.length > shown.length && (
        <button type="button" className="outline-more" onClick={() => setLimit((l) => l + CHUNK)}>
          Show more ({rows.length - shown.length} remaining)
        </button>
      )}
    </div>
  )
}
