import { useEffect, useRef, useState } from 'react'
import type { KeyboardEvent } from 'react'
import { listFormFields, setFieldValue } from '../api/ipc'
import type { DocInfo, FieldValue, FormFieldInfo } from '../api/types'
import type { ApplyTextEdit } from '../textedit/useTextEditing'

const MAX_TEXT_CHARS = 10_000

interface Props {
  doc: DocInfo
  page: number
  scale: number
  /** Shade every widget. */
  highlight: boolean
  /** Real controls; without it only the outlines show. */
  interactive: boolean
  applyEdit: ApplyTextEdit
}

type Commit = (field: FormFieldInfo, value: FieldValue) => Promise<boolean>

function textOf(field: FormFieldInfo): string {
  const { value } = field
  if (value.kind === 'text') return value.text
  if (value.kind === 'choice') return value.values[0] ?? ''
  return ''
}

/** A text box, or a typed-in combo: the draft is sent on blur or Enter, Escape puts the old text back. */
function TextControl({ field, scale, disabled, commit }: { field: FormFieldInfo; scale: number; disabled: boolean; commit: Commit }) {
  const initial = textOf(field)
  const [draft, setDraft] = useState(initial)
  const sent = useRef(initial)
  const over = Math.max(0, [...draft].length - MAX_TEXT_CHARS)
  const asChoice = field.kind === 'combo'

  async function send() {
    if (draft === sent.current || over > 0) return
    sent.current = draft
    const value: FieldValue = asChoice ? { kind: 'choice', values: draft ? [draft] : [] } : { kind: 'text', text: draft }
    if (!(await commit(field, value))) {
      sent.current = initial
      setDraft(initial)
    }
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.preventDefault()
      sent.current = initial
      setDraft(initial)
    } else if (event.key === 'Enter' && (!field.multiline || event.metaKey || event.ctrlKey)) {
      event.preventDefault()
      void send()
    }
  }

  const style = {
    fontSize: Math.min(field.rect.h * scale * 0.7, 14 * scale),
    textAlign: (['left', 'center', 'right'] as const)[field.align] ?? 'left',
  }
  const common = {
    'aria-label': field.name, value: draft, disabled: disabled || field.readOnly, style,
    maxLength: field.maxLen ?? undefined, onBlur: () => void send(), onKeyDown,
    required: field.required,
  }
  return (
    <>
      {field.multiline
        ? <textarea {...common} onChange={(event) => setDraft(event.target.value)} />
        : <input {...common} type={field.password ? 'password' : 'text'} onChange={(event) => setDraft(event.target.value)}
            list={asChoice ? `form-options-${field.widget}` : undefined} />}
      {asChoice && (
        <datalist id={`form-options-${field.widget}`}>
          {field.options.map((option) => <option key={option.export} value={option.export}>{option.label}</option>)}
        </datalist>
      )}
      {over > 0 && <p role="alert" className="form-over">Remove {over} characters to save.</p>}
    </>
  )
}

function Control({ field, scale, disabled, commit }: { field: FormFieldInfo; scale: number; disabled: boolean; commit: Commit }) {
  const off = disabled || field.readOnly
  switch (field.kind) {
    case 'text':
      return <TextControl field={field} scale={scale} disabled={disabled} commit={commit} />
    case 'checkbox':
      return <input type="checkbox" aria-label={field.name} disabled={off} checked={field.value.kind === 'checked' && field.value.on}
        onChange={(event) => void commit(field, { kind: 'checked', on: event.target.checked })} />
    case 'radio':
      return <input type="radio" name={`field-${field.field}`} aria-label={`${field.name} ${field.onState ?? ''}`.trim()}
        disabled={off || field.onState === null}
        checked={field.value.kind === 'choice' && field.onState !== null && field.value.values[0] === field.onState}
        onChange={() => { if (field.onState !== null) void commit(field, { kind: 'choice', values: [field.onState] }) }} />
    case 'combo':
      if (field.editable) return <TextControl field={field} scale={scale} disabled={disabled} commit={commit} />
      return (
        <select aria-label={field.name} disabled={off} value={textOf(field)}
          onChange={(event) => void commit(field, { kind: 'choice', values: event.target.value ? [event.target.value] : [] })}>
          <option value="" />
          {field.options.map((option) => <option key={option.export} value={option.export}>{option.label}</option>)}
        </select>
      )
    case 'list': {
      const chosen = field.value.kind === 'choice' ? field.value.values : []
      return (
        <select aria-label={field.name} disabled={off} multiple={field.multiSelect} size={Math.max(2, Math.min(field.options.length, 8))}
          defaultValue={field.multiSelect ? chosen : (chosen[0] ?? '')}
          onChange={(event) => void commit(field, { kind: 'choice', values: [...event.target.selectedOptions].map((o) => o.value) })}>
          {field.options.map((option) => <option key={option.export} value={option.export}>{option.label}</option>)}
        </select>
      )
    }
    case 'signature':
      return <div role="img" aria-label={`Signature field ${field.name}`} className="form-inert" />
    case 'pushbutton':
      return <div role="img" aria-label={`Button ${field.name}`} className="form-inert" />
  }
}

/** The widgets of one page as real controls (or outlines), at the widgets' own rectangles and in tab order. */
export default function FormLayer({ doc, page, scale, highlight, interactive, applyEdit }: Props) {
  // The previous list stays on screen while the next revision's list loads (no flash, no lost focus).
  const [listed, setListed] = useState<{ doc: number; page: number; items: FormFieldInfo[] }>()
  const [busy, setBusy] = useState(false)
  const pending = useRef(false)

  useEffect(() => {
    let live = true
    void listFormFields(doc.id, page, doc.revision)
      .then((items) => { if (live) setListed({ doc: doc.id, page, items }) })
      .catch(() => { if (live) setListed({ doc: doc.id, page, items: [] }) })
    return () => { live = false }
  }, [doc.id, doc.revision, page])

  const items = listed?.doc === doc.id && listed.page === page ? [...listed.items].sort((a, b) => a.tab - b.tab) : []

  const commit: Commit = async (field, value) => {
    if (pending.current) return false
    pending.current = true
    setBusy(true)
    try {
      const next = await applyEdit(() => setFieldValue(doc.id, page, doc.revision, { field: field.field, value }))
      return next !== null
    } finally {
      pending.current = false
      setBusy(false)
    }
  }

  return (
    <div className={`form-layer${highlight ? ' form-highlight' : ''}`}>
      {items.map((field) => (
        <div
          key={`${field.widget}:${JSON.stringify(field.value)}`}
          className={`form-widget form-${field.kind}`}
          style={{ left: field.rect.x * scale, top: field.rect.y * scale, width: field.rect.w * scale, height: field.rect.h * scale }}
        >
          {interactive && <Control field={field} scale={scale} disabled={busy} commit={commit} />}
        </div>
      ))}
    </div>
  )
}
