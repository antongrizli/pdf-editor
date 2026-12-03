import { useEffect, useRef, useState } from 'react'
import type { KeyboardEvent } from 'react'
import { cycleFocus } from './focusTrap'

interface Props {
  fileName: string
  wrongPassword: boolean
  message?: string
  /** Label of the submit button (default "Open"). */
  submitLabel?: string
  onSubmit(pw: string): void
  onCancel(): void
}

export default function PasswordDialog({ fileName, wrongPassword, message, submitLabel = 'Open', onSubmit, onCancel }: Props) {
  const [pw, setPw] = useState('')
  const formRef = useRef<HTMLFormElement>(null)
  const inputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null
    inputRef.current?.focus()
    return () => previous?.focus?.()
  }, [])

  useEffect(() => {
    if (wrongPassword) inputRef.current?.select()
  }, [wrongPassword])

  function onKeyDown(e: KeyboardEvent<HTMLFormElement>) {
    if (e.key === 'Escape') {
      e.preventDefault()
      onCancel()
      return
    }
    if (e.key === 'Tab') cycleFocus(formRef.current, e)
  }

  return (
    <div className="modal-backdrop">
      <form
        ref={formRef}
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="pw-title"
        aria-describedby="pw-desc"
        onKeyDown={onKeyDown}
        onSubmit={(e) => {
          e.preventDefault()
          onSubmit(pw)
        }}
      >
        <h2 id="pw-title">Password required</h2>
        <p id="pw-desc">{message ?? `${fileName} is password protected.`}</p>
        {wrongPassword && (
          <p id="pw-error" role="alert">
            Incorrect password.
          </p>
        )}
        <label htmlFor="pw-input">Password</label>
        <input
          id="pw-input"
          ref={inputRef}
          type="password"
          value={pw}
          aria-invalid={wrongPassword ? 'true' : undefined}
          aria-describedby={wrongPassword ? 'pw-error' : undefined}
          onChange={(e) => setPw(e.target.value)}
        />
        <div className="modal-actions">
          <button type="button" onClick={onCancel}>
            Cancel
          </button>
          <button type="submit">{submitLabel}</button>
        </div>
      </form>
    </div>
  )
}
