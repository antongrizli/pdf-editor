import { useLayoutEffect, useRef, useState } from 'react'
import type { KeyboardEvent } from 'react'
import { describeError, isCoreError } from '../errors'
import type { ConversionFormat } from '../api/ipc'

interface Props {
  pageCount: number
  currentPage: number
  selected: number[]
  onLoad(pages: number[]): Promise<string>
  onSave(pages: number[], format: ConversionFormat, markdown?: string): Promise<boolean>
  onRebuild(pages: number[], markdown: string, replace: boolean): Promise<boolean>
  onDirtyChange?(dirty: boolean): void
  onClose(applied?: boolean): void
}

export default function ConversionDialog({ pageCount, currentPage, selected, onLoad, onSave, onRebuild, onDirtyChange, onClose }: Props) {
  const [scope, setScope] = useState('all')
  const [markdown, setMarkdown] = useState<string>()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string>()
  const [saved, setSaved] = useState<string>()
  const inFlight = useRef(false)
  const dialog = useRef<HTMLDivElement>(null)
  const pagePicker = useRef<HTMLSelectElement>(null)
  const editor = useRef<HTMLTextAreaElement>(null)
  const restoreFocus = useRef<HTMLElement | null>(null)
  const lastSaved = useRef('')
  const drafting = markdown !== undefined
  const pages = scope === 'current' ? [currentPage]
    : scope === 'selected' ? [...selected].sort((a, b) => a - b)
    : Array.from({ length: pageCount }, (_, index) => index)

  useLayoutEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null
    pagePicker.current?.focus()
    return () => previous?.focus()
  }, [])

  useLayoutEffect(() => {
    if (drafting) editor.current?.focus()
  }, [drafting])

  useLayoutEffect(() => {
    const control = restoreFocus.current
    if (busy || !control) return
    restoreFocus.current = null
    if (control.isConnected) control.focus()
  }, [busy])

  async function run(operation: () => Promise<void>) {
    if (inFlight.current) return
    inFlight.current = true
    restoreFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null
    dialog.current?.focus()
    setBusy(true)
    setError(undefined)
    setSaved(undefined)
    try {
      await operation()
    } catch (cause) {
      setError(isCoreError(cause) ? describeError(cause) : String(cause))
    } finally {
      inFlight.current = false
      setBusy(false)
    }
  }

  function keyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === 'Escape') {
      event.stopPropagation()
      if (!inFlight.current) onClose()
    }
    if (event.key !== 'Tab') return
    const controls = dialog.current?.querySelectorAll<HTMLElement>('button:enabled, select:enabled, textarea:enabled')
    const first = controls?.item(0)
    const last = controls?.item((controls?.length ?? 0) - 1)
    if (!first || !last) {
      event.preventDefault()
      dialog.current?.focus()
      return
    }
    const outside = !dialog.current?.contains(document.activeElement)
    if (event.shiftKey ? outside || document.activeElement === first : outside || document.activeElement === last) {
      event.preventDefault()
      const target = event.shiftKey ? last : first
      target.focus()
    }
  }

  return <div className="modal-backdrop">
    <div className="modal conversion-dialog" role="dialog" aria-modal="true" aria-labelledby="conversion-title"
      ref={dialog} onKeyDown={keyDown} tabIndex={-1}>
      <h2 id="conversion-title">Convert document</h2>
      <p>Conversion rebuilds the page layout. Use it to edit or reuse the content.</p>
      <label htmlFor="conversion-pages">Pages</label>
      <select id="conversion-pages" ref={pagePicker} value={scope} disabled={busy || drafting}
        onChange={(event) => setScope(event.currentTarget.value)}>
        <option value="all">All pages ({pageCount})</option>
        <option value="current">Current page ({currentPage + 1})</option>
        {selected.length > 0 && <option value="selected">Selected pages ({selected.length})</option>}
      </select>
      {drafting && <>
        <label htmlFor="conversion-markdown">Markdown</label>
        <textarea id="conversion-markdown" ref={editor} value={markdown} readOnly={busy} spellCheck={false}
          onChange={(event) => {
            const next = event.currentTarget.value
            setMarkdown(next)
            onDirtyChange?.(next !== lastSaved.current)
          }} />
      </>}
      {busy && <p role="status">Working…</p>}
      {saved && <p role="status">{saved}</p>}
      {error && <p role="alert">{error}</p>}
      <div className="modal-actions">
        <button type="button" disabled={busy} onClick={() => onClose()}>Close</button>
        {!drafting ? <>
          <button type="button" disabled={busy} onClick={() => void run(async () => {
            const loaded = await onLoad(pages)
            lastSaved.current = loaded
            setMarkdown(loaded)
          })}>Edit Markdown</button>
          <button type="button" disabled={busy} onClick={() => void run(async () => {
            if (await onSave(pages, 'docx')) setSaved('DOCX exported.')
          })}>Export DOCX…</button>
        </> : <>
          <button type="button" disabled={busy} onClick={() => void run(async () => {
            if (await onSave(pages, 'markdown', markdown)) {
              lastSaved.current = markdown
              onDirtyChange?.(false)
              setSaved('Markdown saved.')
            }
          })}>Save Markdown…</button>
          <button type="button" disabled={busy || !markdown.trim()} onClick={() => void run(async () => {
            if (await onRebuild(pages, markdown, false)) onClose(true)
          })}>Create PDF</button>
          <button type="button" disabled={busy || !markdown.trim()} onClick={() => void run(async () => {
            if (await onRebuild(pages, markdown, true)) onClose(true)
          })}>Replace pages…</button>
        </>}
      </div>
    </div>
  </div>
}
