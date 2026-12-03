import { useState } from 'react'
import type { RectPt } from '../api/types'
import Icon from './icons'
import './formatPanel.css'

interface Props {
  /** The active text area in page points, or null when none is open. */
  frame: RectPt | null
  onFrame(frame: RectPt): void
  collapsed: boolean
  onToggle(): void
}

const FIELDS = [
  ['x', 'X'], ['y', 'Y'], ['w', 'Width'], ['h', 'Height'],
] as const
type Key = (typeof FIELDS)[number][0]

/** Position and size of the active text area, in points. */
export default function FormatPanel({ frame, onFrame, collapsed, onToggle }: Props) {
  const [draft, setDraft] = useState<{ key: Key; text: string; valid: boolean } | null>(null)

  if (collapsed) {
    return (
      <aside className="format-panel format-panel-collapsed">
        <button className="icon-btn" type="button" aria-label="Show format panel" title="Show format panel" onClick={onToggle}>
          <Icon name="panel-right" />
        </button>
      </aside>
    )
  }

  function change(key: Key, text: string) {
    const number = text.trim() === '' ? Number.NaN : Number(text)
    const valid = Number.isFinite(number)
    setDraft({ key, text, valid })
    if (valid && frame) onFrame({ ...frame, [key]: number })
  }

  return (
    <aside className="format-panel" aria-label="Format panel">
      <div className="format-panel-header">
        <h2>Text area</h2>
        <button className="icon-btn" type="button" aria-label="Hide format panel" title="Hide format panel" onClick={onToggle}>
          <Icon name="panel-right" />
        </button>
      </div>
      {frame === null && <p className="format-panel-empty">Select a text block to set its position and size.</p>}
      <div className="format-panel-fields">
        {FIELDS.map(([key, label]) => {
          const editing = draft?.key === key
          return (
            <label key={key}>
              <span aria-hidden="true">{label}</span>
              <input
                type="text"
                aria-label={label}
                inputMode="decimal"
                disabled={frame === null}
                aria-invalid={editing && !draft.valid ? true : undefined}
                value={editing ? draft.text : frame ? frame[key].toFixed(1) : ''}
                onChange={({ currentTarget }) => change(key, currentTarget.value)}
                onBlur={() => setDraft(null)}
              />
              <span className="format-panel-unit" aria-hidden="true">pt</span>
            </label>
          )
        })}
      </div>
    </aside>
  )
}
