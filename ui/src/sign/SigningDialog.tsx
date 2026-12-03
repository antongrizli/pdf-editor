import { useEffect, useId, useRef } from 'react'
import type { FormEvent, ReactNode } from 'react'
import { cycleFocus } from '../viewer/focusTrap'

export default function SigningDialog({ title, busy = false, onClose, onSubmit, children }: {
  title: string
  busy?: boolean
  onClose(): void
  onSubmit?(event: FormEvent): void
  children: ReactNode
}) {
  const id = useId()
  const form = useRef<HTMLFormElement>(null)
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null
    form.current?.focus()
    return () => previous?.focus()
  }, [])
  return <div className="modal-backdrop signing-backdrop">
    <form className="modal signing-dialog" ref={form} tabIndex={-1} role="dialog" aria-modal="true" aria-labelledby={id}
      onSubmit={(event) => { event.preventDefault(); if (!busy) onSubmit?.(event) }}
      onKeyDown={(event) => {
        if (event.key === 'Tab') cycleFocus(form.current, event)
        if (event.key === 'Escape' && !busy) onClose()
      }}>
      <h2 id={id}>{title}</h2>
      {children}
    </form>
  </div>
}
