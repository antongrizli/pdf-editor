import { invoke } from '@tauri-apps/api/core'
import { expect, test, vi } from 'vitest'
import { getSignatureState } from './ipc'
import type { SignatureState } from './types'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

function describeState(state: SignatureState): string {
  switch (state.kind) {
    case 'none': return 'none'
    case 'emptyField': return 'empty field'
    case 'unreadable': return 'unreadable'
    case 'signed': return state.signatures.map((s) => `${s.signer}:${s.status}`).join(',')
  }
}

test('getSignatureState asks for one document and returns the tagged state', async () => {
  const signed: SignatureState = {
    kind: 'signed',
    signatures: [{ signer: 'Ada', signedAt: '2026-11-20T10:15:00+01:00', status: 'validButChanged', coversWholeFile: false }],
  }
  vi.mocked(invoke).mockResolvedValueOnce(signed)
  const state = await getSignatureState(4)
  expect(invoke).toHaveBeenLastCalledWith('get_signature_state', { doc: 4 })
  expect(describeState(state)).toBe('Ada:validButChanged')
  vi.mocked(invoke).mockResolvedValueOnce({ kind: 'none' })
  expect(describeState(await getSignatureState(4))).toBe('none')
})
