import type { CoreError } from './api/types'

export function describeError(e: CoreError): string {
  switch (e.kind) {
    case 'InvalidPdf':
      return 'This file is not a valid PDF or is damaged.'
    case 'WrongPassword':
      return 'Incorrect password.'
    case 'PasswordRequired':
      return 'This file is password protected.'
    case 'Io':
      return `The file could not be read or written: ${e.message}`
    case 'UnknownDoc':
      return 'This document is no longer open. Please open it again.'
    case 'PageOutOfRange':
      return `Page ${e.message.page + 1} does not exist (the document has ${e.message.count}).`
    case 'InvalidRequest':
      return `The request was not valid: ${e.message}`
    case 'Pdfium':
      return `The PDF engine reported a problem: ${e.message}`
    case 'Stale':
      return 'The page changed while you were editing, so the edit was not applied.'
    case 'TextReadBack':
      return 'The PDF did not preserve the edited text, so the edit was not applied.'
    case 'Cancelled':
      // The user stopped it; there is nothing to report.
      return ''
    case 'WorkerGone':
      return 'The rendering engine stopped unexpectedly. Please restart the app.'
    default: {
      const unreachable: never = e
      return String(unreachable)
    }
  }
}

export function isCoreError(e: unknown): e is CoreError {
  return typeof e === 'object' && e !== null && 'kind' in e && typeof (e as { kind: unknown }).kind === 'string'
}
