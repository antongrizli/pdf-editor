import { useRef, useState } from 'react'
import type { CertificateAppearance, DocInfo, RectPt, Signature } from '../api/types'
import { chooseCertificatePath, chooseSavePath } from '../api/ipc'
import { describeError, isCoreError } from '../errors'
import SigningDialog from './SigningDialog'

export function copyName(doc: DocInfo, suffix: string) {
  return `${(doc.path ?? doc.title).replace(/\.pdf$/i, '')} (${suffix}).pdf`
}

function defaultRect(page: DocInfo['pages'][number]): RectPt {
  const w = Math.min(200, page.widthPt * 0.8)
  const h = Math.min(60, page.heightPt * 0.2)
  return { x: Math.min(10, page.widthPt - w), y: Math.max(0, page.heightPt - h - 20), w, h }
}

export default function CertificateDialog({ doc, currentPage, signatures, onSign, onClose }: {
  doc: DocInfo
  currentPage: number
  signatures: Signature[]
  onSign(certificate: string, password: string, dest: string, appearance?: CertificateAppearance): Promise<void>
  onClose(): void
}) {
  const [certificate, setCertificate] = useState('')
  const [visible, setVisible] = useState(false)
  const [page, setPage] = useState(Math.min(currentPage, doc.pages.length - 1))
  const [rect, setRect] = useState(() => defaultRect(doc.pages[page]))
  const [signature, setSignature] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const pending = useRef(false)
  const password = useRef<HTMLInputElement>(null)
  const { widthPt, heightPt } = doc.pages[page]
  const fits = [rect.x, rect.y, rect.w, rect.h].every(Number.isFinite)
    && rect.x >= 0 && rect.y >= 0 && rect.w >= 1 && rect.h >= 1
    && rect.x + rect.w <= widthPt && rect.y + rect.h <= heightPt

  async function run(action: () => Promise<void>) {
    if (pending.current) return
    pending.current = true
    setBusy(true)
    setError('')
    try {
      await action()
    } catch (e) {
      setError(isCoreError(e) ? describeError(e) : 'The operation could not be completed.')
    } finally {
      pending.current = false
      setBusy(false)
    }
  }
  return <SigningDialog title="Sign with certificate" busy={busy} onClose={onClose} onSubmit={() => {
    if (!certificate || (visible && !fits)) return
    void run(async () => {
      const dest = await chooseSavePath(copyName(doc, 'signed'))
      if (!dest) return
      const value = password.current?.value ?? ''
      if (password.current) password.current.value = ''
      const stamp = signatures.find((item) => item.id === signature)
      await onSign(certificate, value, dest, visible ? { page, rect, png: stamp?.png } : undefined)
    })
  }}>
    <div className="signature-options">
      <button type="button" disabled={busy} onClick={() => void run(async () => {
        const path = await chooseCertificatePath()
        if (path) setCertificate(path)
      })}>Choose certificate…</button>
      <span>{certificate ? certificate.split(/[\\/]/).pop() : 'PKCS #12 (.p12 or .pfx)'}</span>
    </div>
    <label>Certificate password <input type="password" ref={password} autoComplete="off" disabled={busy} /></label>
    <label><input type="checkbox" checked={visible} disabled={busy}
      onChange={(event) => setVisible(event.target.checked)} /> Show signer and date on the page</label>
    {visible && <fieldset disabled={busy}>
      <legend>Visible signature</legend>
      <label>Page <select value={page} onChange={(event) => {
        const index = Number(event.target.value)
        setPage(index)
        setRect(defaultRect(doc.pages[index]))
      }}>{doc.pages.map(({ index }) => <option value={index} key={index}>{index + 1}</option>)}</select></label>
      <div className="certificate-geometry">
        {([['x', 'Left'], ['y', 'Top'], ['w', 'Width'], ['h', 'Height']] as const).map(([key, label]) =>
          <label key={key}>{label} (pt) <input type="number" min={key === 'x' || key === 'y' ? 0 : 1} step="any"
            value={Number.isNaN(rect[key]) ? '' : rect[key]}
            onChange={(event) => setRect({ ...rect, [key]: event.target.valueAsNumber })} /></label>)}
      </div>
      {signatures.length > 0 && <label>Signature image <select value={signature}
        onChange={(event) => setSignature(event.target.value)}>
        <option value="">No image</option>
        {signatures.map((item) => <option value={item.id} key={item.id}>{item.name}</option>)}
      </select></label>}
      {!fits && <p role="status">The signature needs to fit within the page.</p>}
    </fieldset>}
    {error && <p role="alert">{error}</p>}
    <div className="modal-actions">
      <button type="button" disabled={busy} onClick={onClose}>Cancel</button>
      <button type="submit" disabled={busy || !certificate || (visible && !fits)}>{busy ? 'Working…' : 'Sign and save copy'}</button>
    </div>
  </SigningDialog>
}
