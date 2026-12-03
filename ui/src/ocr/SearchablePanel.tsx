import { useState } from 'react'
import type { SearchableStatus } from './useSearchable'

interface Props {
  pages: number[]
  currentPage: number
  status: SearchableStatus
  editScan?: boolean
  disabled?: boolean
  /** Offers the opt-in faster, less accurate recognition. */
  allowFast?: boolean
  onStart(pages: number[], fast?: true, maxDpi?: number): void
  onCancel(): void
  onClose(): void
}

function statusLine(status: SearchableStatus) {
  switch (status.kind) {
    case 'running': {
      const progress = status.progress
      if (!progress) return 'Starting recognition…'
      if (progress.stage === 'waiting') return 'Waiting for the previous OCR request to finish…'
      if (progress.stage === 'prepared') return 'Recognition complete.'
      return `${progress.stage === 'recognizing' ? 'Recognizing' : 'Preparing'} page ${(progress.page ?? 0) + 1} (${progress.completed + 1} of ${progress.total})…`
    }
    case 'committing': return 'Verifying and applying searchable text…'
    case 'cancelled': return 'Recognition cancelled.'
    case 'empty': return 'No text recognized.'
    case 'stale': return 'The document changed. Run recognition again to use the current pages.'
    case 'complete': return `Made ${status.pages} ${status.pages === 1 ? 'page' : 'pages'} searchable.${status.skipped ? ` Skipped ${status.skipped}.` : ''}`
    case 'error': return status.message
    default: return null
  }
}

export function SearchablePanel({ pages, currentPage, status, editScan, disabled, allowFast, onStart, onCancel, onClose }: Props) {
  const [currentOnly, setCurrentOnly] = useState(true)
  const [fast, setFast] = useState(false)
  const [maxDpi, setMaxDpi] = useState('')
  const canUseCurrent = pages.includes(currentPage)
  const busy = status.kind === 'running' || status.kind === 'committing'
  const message = statusLine(status)

  return (
    <section className="ocr-panel" aria-label={editScan ? 'Edit scanned text' : 'Searchable PDF'}>
      {!editScan && <fieldset disabled={busy || disabled}>
        <legend>Pages</legend>
        <label><input type="radio" name="ocr-scope" checked={currentOnly && canUseCurrent}
          disabled={!canUseCurrent} onChange={() => setCurrentOnly(true)} /> Current page ({currentPage + 1})</label>
        <label><input type="radio" name="ocr-scope" checked={!currentOnly || !canUseCurrent}
          onChange={() => setCurrentOnly(false)} /> All eligible pages ({pages.length})</label>
      </fieldset>}
      <p>Language is detected automatically.</p>
      {allowFast && !editScan && <label>
        <input type="checkbox" checked={fast} disabled={busy || disabled}
          onChange={(event) => setFast(event.currentTarget.checked)} /> Fast recognition (less accurate; may garble Cyrillic)
      </label>}
      {allowFast && !editScan && <label>
        Resolution <select value={maxDpi} disabled={busy || disabled}
          onChange={(event) => setMaxDpi(event.currentTarget.value)}>
          <option value="">Automatic</option>
          <option value="200">200 DPI</option>
          <option value="150">150 DPI</option>
        </select>
      </label>}
      <div className="ocr-actions">
        <button type="button" disabled={busy || disabled || (editScan ? !canUseCurrent : !pages.length)}
          onClick={() => {
            const chosen = editScan || (currentOnly && canUseCurrent) ? [currentPage] : pages
            const chooses = allowFast && !editScan
            if (chooses && maxDpi) onStart(chosen, fast || undefined, Number(maxDpi))
            else if (chooses && fast) onStart(chosen, true)
            else onStart(chosen)
          }}>{editScan ? 'Recognize current page' : 'Make searchable'}</button>
        {status.kind === 'running' && <button type="button" onClick={onCancel}>Cancel</button>}
        <button type="button" onClick={onClose}>Close</button>
        {message && <span role="status">{message}</span>}
      </div>
    </section>
  )
}
