import type { SignatureInfo, SignatureState, SigStatus } from '../api/types'
import SigningDialog from './SigningDialog'

const status: Record<SigStatus, string> = {
  valid: 'Valid',
  validButChanged: 'Changes after signing',
  modified: 'Modified',
  unknown: 'Unknown status',
}

export function signatureLabel(info: SignatureInfo): string {
  return `Signed by ${info.signer || 'unknown signer'} · ${status[info.status]}`
}

export default function SignedBanner({ state, original, onClose }: { state: SignatureState; original: boolean; onClose(): void }) {
  return <SigningDialog title="Document signatures" onClose={onClose}>
    {state.kind === 'signed' ? <>
      {original && <p>These signatures describe the saved PDF.</p>}
      <ul>
        {state.signatures.map((info, index) => <li key={index}>
          <div>{signatureLabel(info)}</div>
          {info.signedAt && <time dateTime={info.signedAt}>{info.signedAt}</time>}
        </li>)}
      </ul>
      <p>Validation checks the signed bytes and the certificate’s public key. Certificate trust is unchecked.</p>
    </> : <p>{state.kind === 'unreadable' ? 'The signature status could not be determined.'
      : state.kind === 'emptyField' ? 'This PDF has an empty signature field.' : 'This PDF has no certificate signatures.'}</p>}
    <div className="modal-actions"><button type="button" onClick={onClose}>Close</button></div>
  </SigningDialog>
}
