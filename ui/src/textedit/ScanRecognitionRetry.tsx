import { useEffect, useRef, useState } from 'react'
import { retryScanLine } from '../api/ipc'
import type { ScanRetry } from '../api/ipc'
import { describeError, isCoreError } from '../errors'

export default function ScanRecognitionRetry({ preparationId, lineId, onPick, disabled }: {
  preparationId: string
  lineId: number
  onPick(text: string): void
  disabled: boolean
}) {
  const [pending, setPending] = useState(false)
  const [result, setResult] = useState<ScanRetry>()
  const [error, setError] = useState('')
  const request = useRef<object | null>(null)
  useEffect(() => () => { request.current = null }, [])

  async function retry() {
    if (request.current) return
    const token = {}
    request.current = token
    setPending(true)
    setResult(undefined)
    setError('')
    try {
      const next = await retryScanLine(preparationId, lineId)
      if (request.current === token) setResult(next)
    } catch (failure) {
      if (request.current === token) setError(isCoreError(failure) ? describeError(failure) : 'Could not retry recognition.')
    } finally {
      if (request.current === token) {
        request.current = null
        setPending(false)
      }
    }
  }

  let preview: string | undefined
  if (result) {
    let bytes = ''
    for (let offset = 0; offset < result.preview.length; offset += 8192) {
      bytes += String.fromCharCode(...result.preview.slice(offset, offset + 8192))
    }
    preview = `data:image/png;base64,${btoa(bytes)}`
  }

  return <section className="scan-retry" aria-label="Scan recognition" data-text-toolbar="">
    <button type="button" disabled={disabled || pending} onClick={() => void retry()}>Retry Recognition</button>
    {pending && <span role="status">Re-reading the scan line…</span>}
    {error && <span role="alert">{error}</span>}
    {result && <div className="scan-retry-results">
      {preview && <img src={preview} alt="Original scanned line" />}
      {result.readings.length ? result.readings.map(({ method, text }) => (
        <button type="button" key={method} disabled={disabled} onClick={() => {
          onPick(text)
          setResult(undefined)
        }}><strong>{method}</strong> {text}</button>
      )) : <p role="status">No alternative reading found. You can type the correction.</p>}
    </div>}
  </section>
}
