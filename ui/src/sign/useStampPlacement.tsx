import { useEffect, useRef, useState } from 'react'
import type { DocInfo, RectPt, Signature } from '../api/types'
import { getSignatureStamps, placeSignature, reviseSignature } from '../api/ipc'
import type { ApplyTextEdit } from '../textedit/useTextEditing'
import SignaturePlacement, { SignatureAdjustment } from './SignaturePlacement'

interface Stamp { id: number; page: number; rotation: number; signature: Signature; rect: RectPt }
interface Stamps { doc: number; revision: number; items: Stamp[] }
interface Placement { doc: number; revision: number; signature: Signature }
interface Selection { stamp: Stamp; rect: RectPt; doc: number; revision: number }

export function useStampPlacement(doc: DocInfo | null, currentPage: number, enabled: boolean, applyEdit: ApplyTextEdit) {
  const [stamps, setStamps] = useState<Stamps>()
  const [known, setKnown] = useState<{ doc: number; items: Map<number, Signature> }>()
  const [placement, setPlacement] = useState<Placement>()
  const [selection, setSelection] = useState<Selection>()
  const [busy, setBusy] = useState(false)
  const pending = useRef(false)
  const current = enabled && doc && stamps?.doc === doc.id && stamps.revision === doc.revision ? stamps.items : []
  const choosing = enabled && doc && placement?.doc === doc.id && placement.revision === doc.revision ? placement : undefined
  const selected = enabled && doc && selection?.doc === doc.id && selection.revision === doc.revision ? selection : undefined
  const docId = doc?.id
  const revision = doc?.revision
  useEffect(() => {
    if (!enabled || docId === undefined || revision === undefined || known?.doc !== docId) return
    let live = true
    void getSignatureStamps(docId, currentPage, revision).then((positions) => {
      if (!live || !positions) return
      const items = positions.flatMap((position) => {
        const signature = known.items.get(position.id)
        return signature ? [{ ...position, signature }] : []
      })
      setStamps({ doc: docId, revision, items })
    }).catch(() => {})
    return () => { live = false }
  }, [currentPage, docId, enabled, known, revision])
  const active = !!(selected || choosing)

  function cancel() {
    setPlacement(undefined)
    setSelection(undefined)
  }

  useEffect(() => {
    if (!active) return
    const escape = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !pending.current) {
        event.preventDefault()
        cancel()
      }
    }
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  }, [active])

  async function apply(edit: () => Promise<DocInfo>, adopt: (doc: DocInfo) => void) {
    if (pending.current) return
    pending.current = true
    setBusy(true)
    try {
      const next = await applyEdit(edit)
      if (next) adopt(next)
    } finally {
      pending.current = false
      setBusy(false)
    }
  }

  return {
    active,
    cancel,
    start(signature: Signature) {
      if (!doc || !enabled || pending.current) return
      setSelection(undefined)
      setPlacement({ doc: doc.id, revision: doc.revision, signature })
    },
    render(page: number, scale: number) {
      if (!enabled || !doc) return null
      const size = doc.pages[page]
      if (choosing) return <SignaturePlacement key={`placing:${page}`} page={size} scale={scale} signature={choosing.signature}
        busy={busy} onPick={(rect) => {
          void apply(async () => (await placeSignature(doc.id, page, doc.revision, rect, choosing.signature.png)).info, (next) => {
            const stamp = { id: next.revision, page, rect, rotation: 0, signature: choosing.signature }
            setKnown((previous) => {
              const items = new Map(previous?.doc === next.id ? previous.items : [])
              items.set(stamp.id, stamp.signature)
              return { doc: next.id, items }
            })
            setStamps({ doc: next.id, revision: next.revision, items: [...current, stamp] })
            setPlacement(undefined)
            setSelection({ stamp, rect, doc: next.id, revision: next.revision })
          })
        }} />
      if (selected?.stamp.page === page) {
        const { stamp, rect } = selected
        function update(nextRect: RectPt | null) {
          if (!doc) return
          void apply(() => reviseSignature(doc.id, page, doc.revision, stamp.id, nextRect), (next) => {
            const updated = nextRect ? { ...stamp, rect: nextRect } : undefined
            const items = current.flatMap((item) => item.id !== stamp.id || item.page !== stamp.page ? [item] : updated ? [updated] : [])
            setStamps({ doc: next.id, revision: next.revision, items })
            setSelection(updated ? { stamp: updated, rect: updated.rect, doc: next.id, revision: next.revision } : undefined)
          })
        }
        return <SignatureAdjustment page={size} scale={scale} signature={stamp.signature} rect={rect} original={stamp.rect} rotation={stamp.rotation} busy={busy}
          onChange={(rect) => setSelection({ ...selected, rect })} onSave={() => update(rect)}
          onRemove={() => update(null)} onClose={cancel} />
      }
      return current.filter((item) => item.page === page).map((stamp) => <button key={stamp.id}
        type="button" className="signature-pick-on-page" aria-label={`Adjust ${stamp.signature.name}`}
        style={{ left: stamp.rect.x * scale, top: stamp.rect.y * scale, width: stamp.rect.w * scale, height: stamp.rect.h * scale }}
        onClick={() => setSelection({ stamp, rect: stamp.rect, doc: doc.id, revision: doc.revision })} />)
    },
  }
}
