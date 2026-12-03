import { useEffect, useId, useRef } from 'react'
import type { KeyboardEvent } from 'react'
import { cycleFocus } from '../viewer/focusTrap'

interface Props {
  /** The dropped files' names, in drop order. */
  names: string[]
  onNewWindow(): void
  onHere(): void
  onCancel(): void
}

/** Asks where dropped PDFs open when this window already shows a document. */
export default function DropChoiceDialog({ names, onNewWindow, onHere, onCancel }: Props) {
  const id = useId()
  const dialogRef = useRef<HTMLDivElement>(null)
  const defaultRef = useRef<HTMLButtonElement>(null)

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null
    defaultRef.current?.focus()
    return () => previous?.focus?.()
  }, [])

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    if (e.key === 'Escape') {
      e.preventDefault()
      onCancel()
      return
    }
    if (e.key === 'Tab') cycleFocus(dialogRef.current, e)
  }

  const title = names.length === 1 ? `Open ${names[0]}?` : `Open ${names.length} PDFs?`
  return (
    <div className="modal-backdrop">
      <div
        ref={dialogRef}
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby={`${id}-title`}
        aria-describedby={`${id}-desc`}
        onKeyDown={onKeyDown}
      >
        <h2 id={`${id}-title`}>{title}</h2>
        <p id={`${id}-desc`}>A document is already open in this window.</p>
        <div className="modal-actions">
          <button type="button" ref={defaultRef} onClick={onNewWindow}>
            Open in New Window
          </button>
          <button type="button" onClick={onHere}>
            Open Here
          </button>
          <button type="button" onClick={onCancel}>
            Cancel
          </button>
        </div>
      </div>
    </div>
  )
}
