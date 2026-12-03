import { useEffect, useRef, useState } from 'react'
import type { CSSProperties } from 'react'
import { MAX_TEXT_CHARS } from './markupTools'

interface Props {
  label: string
  initial: string
  /** A note may be empty; free text may not. */
  allowEmpty?: boolean
  style?: CSSProperties
  onSave(text: string): void
  onCancel(): void
}

/** A small popover with a labelled text box: Save or ⌘/Ctrl+Enter saves, Escape cancels. */
export default function AnnotationTextEditor({ label, initial, allowEmpty = false, style, onSave, onCancel }: Props) {
  const [text, setText] = useState(initial)
  const box = useRef<HTMLTextAreaElement>(null)
  useEffect(() => { box.current?.focus() }, [])
  const over = Math.max(0, [...text].length - MAX_TEXT_CHARS)
  const valid = over === 0 && (allowEmpty || text.trim().length > 0)

  return (
    <div className="annotation-editor" role="dialog" aria-label={label} style={style} onPointerDown={(event) => event.stopPropagation()}>
      <textarea
        ref={box}
        aria-label={label}
        value={text}
        rows={4}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === 'Escape') {
            event.preventDefault()
            event.stopPropagation()
            onCancel()
          } else if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
            event.preventDefault()
            if (valid) onSave(text)
          }
        }}
      />
      {over > 0 && <p role="alert" className="annotation-editor-note">Remove {over} characters to save.</p>}
      <div className="annotation-editor-actions">
        <button type="button" onClick={onCancel}>Cancel</button>
        <button type="button" disabled={!valid} onClick={() => onSave(text)}>Save</button>
      </div>
    </div>
  )
}
