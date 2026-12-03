import { useState } from 'react'
import type { Signature } from '../api/types'
import SigningDialog from './SigningDialog'

export default function SignaturePicker({ signatures, warnings, loading, error, onPick, onRemove, onClose }: {
  signatures: Signature[]
  warnings: string[]
  loading: boolean
  error: unknown
  onPick(signature: Signature): void
  onRemove(id: string): Promise<boolean>
  onClose(): void
}) {
  const [removing, setRemoving] = useState<string>()
  return <SigningDialog title="Saved signatures" onClose={onClose} busy={removing !== undefined}>
    {loading && <p role="status">Loading signatures…</p>}
    {!loading && !signatures.length && <p>No saved signatures.</p>}
    {!!error && <p role="alert">The signature library could not be updated.</p>}
    {warnings.length > 0 && <p role="status">{warnings.join(' ')}</p>}
    {signatures.map((signature) => <div key={signature.id} className="signature-options">
      <button type="button" disabled={!!removing} onClick={() => onPick(signature)}>{signature.name}</button>
      <button type="button" disabled={!!removing} aria-label={`Delete ${signature.name} from library`} onClick={() => {
        setRemoving(signature.id)
        void onRemove(signature.id).finally(() => setRemoving(undefined))
      }}>Delete</button>
    </div>)}
    <div className="modal-actions"><button type="button" disabled={!!removing} onClick={onClose}>Close</button></div>
  </SigningDialog>
}
