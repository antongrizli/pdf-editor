import { useEffect, useRef, useState } from 'react'
import type { KeyboardEvent } from 'react'
import { PAGE_PRESETS, resolveNewDocument } from './pageSizes'
import type { NewDocumentRequest, PresetId } from './pageSizes'

interface Props {
  busy?: boolean
  onCreate(request: NewDocumentRequest): void
  onCancel(): void
}

export default function NewDocumentDialog({ busy = false, onCreate, onCancel }: Props) {
  const [size, setSize] = useState<PresetId | 'custom'>('a4')
  const [orientation, setOrientation] = useState<'portrait' | 'landscape'>('portrait')
  const [customWidth, setWidth] = useState('210')
  const [customHeight, setHeight] = useState('297')
  const [unit, setUnit] = useState<'mm' | 'in'>('mm')
  const [pages, setPages] = useState('1')
  const [error, setError] = useState<string>()
  const form = useRef<HTMLFormElement>(null)
  const sizeControl = useRef<HTMLSelectElement>(null)

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null
    sizeControl.current?.focus()
    return () => previous?.focus?.()
  }, [])

  function onKeyDown(event: KeyboardEvent<HTMLFormElement>) {
    if (event.key === 'Escape') {
      event.preventDefault()
      onCancel()
      return
    }
    if (event.key !== 'Tab') return
    const items = Array.from(form.current?.querySelectorAll<HTMLElement>('input:not(:disabled), select:not(:disabled), button:not(:disabled)') ?? [])
    const first = items[0]
    const last = items[items.length - 1]
    const active = document.activeElement
    if (event.shiftKey && (active === first || !form.current?.contains(active))) {
      event.preventDefault()
      last?.focus()
    } else if (!event.shiftKey && (active === last || !form.current?.contains(active))) {
      event.preventDefault()
      first?.focus()
    }
  }

  return (
    <div className="modal-backdrop">
      <form
        className="modal"
        ref={form}
        role="dialog"
        aria-modal="true"
        aria-labelledby="new-document-title"
        onKeyDown={onKeyDown}
        onSubmit={event => {
          event.preventDefault()
          if (busy) return
          const result = resolveNewDocument({ size, orientation, customWidth, customHeight, unit, pages })
          if ('error' in result) setError(result.error)
          else {
            setError(undefined)
            onCreate(result)
          }
        }}
      >
        <h2 id="new-document-title">New Document</h2>
        <label htmlFor="new-page-size">Page size</label>
        <select id="new-page-size" ref={sizeControl} value={size} onChange={event => setSize(event.target.value as PresetId | 'custom')}>
          {Object.entries(PAGE_PRESETS).map(([id, preset]) => <option key={id} value={id}>{preset.label}</option>)}
          <option value="custom">Custom</option>
        </select>
        <fieldset>
          <legend>Orientation</legend>
          <label><input type="radio" name="new-orientation" checked={orientation === 'portrait'} onChange={() => setOrientation('portrait')} />Portrait</label>
          <label><input type="radio" name="new-orientation" checked={orientation === 'landscape'} onChange={() => setOrientation('landscape')} />Landscape</label>
        </fieldset>
        {size === 'custom' && <>
          <label htmlFor="new-page-width">Width</label>
          <input id="new-page-width" inputMode="decimal" value={customWidth} onChange={event => setWidth(event.target.value)} />
          <label htmlFor="new-page-height">Height</label>
          <input id="new-page-height" inputMode="decimal" value={customHeight} onChange={event => setHeight(event.target.value)} />
          <label htmlFor="new-page-units">Units</label>
          <select id="new-page-units" value={unit} onChange={event => setUnit(event.target.value as 'mm' | 'in')}>
            <option value="mm">mm</option><option value="in">in</option>
          </select>
        </>}
        <label htmlFor="new-page-count">Pages</label>
        <input id="new-page-count" inputMode="numeric" value={pages} onChange={event => setPages(event.target.value)} />
        {error && <p role="alert">{error}</p>}
        <div className="modal-actions">
          <button type="button" onClick={onCancel}>Cancel</button>
          <button type="submit" disabled={busy}>Create</button>
        </div>
      </form>
    </div>
  )
}
