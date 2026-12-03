import { useCallback, useEffect, useState } from 'react'
import { getFormInfo } from '../api/ipc'
import type { DocInfo, FormInfo } from '../api/types'
import type { ApplyTextEdit } from '../textedit/useTextEditing'
import FormLayer from './FormLayer'

/**
 * Form state for the window: the document's form info, whether the user is filling it in, and the
 * per-page overlay. Filling belongs to one document and shows only while the editor is on (it can be
 * switched on just before the window enters Editing).
 */
export function useForms(doc: DocInfo | null, enabled: boolean, applyEdit: ApplyTextEdit) {
  const docKey = doc?.id
  const [held, setHeld] = useState<{ doc: number | undefined; filling: boolean }>({ doc: docKey, filling: false })
  const filling = enabled && held.doc === docKey && held.filling
  const setFilling = useCallback((next: boolean) => setHeld({ doc: docKey, filling: next }), [docKey])
  const [highlight, setHighlight] = useState(false)
  const [loaded, setLoaded] = useState<{ doc: number; revision: number; info: FormInfo }>()
  const docId = doc?.id
  const revision = doc?.revision

  useEffect(() => {
    if (docId === undefined || revision === undefined) return
    let live = true
    void getFormInfo(docId)
      .then((info) => { if (live) setLoaded({ doc: docId, revision, info }) })
      .catch(() => {})
    return () => { live = false }
  }, [docId, revision])

  const info = loaded && loaded.doc === docId && loaded.revision === revision ? loaded.info : undefined
  const hasForm = (info?.fields ?? 0) > 0

  return {
    filling,
    setFilling,
    highlight,
    setHighlight,
    info,
    hasForm,
    render(page: number, scale: number) {
      if (!doc || !hasForm) return null
      const interactive = enabled && filling
      if (!interactive && !highlight) return null
      return <FormLayer key={`forms:${page}`} doc={doc} page={page} scale={scale} highlight={highlight} interactive={interactive} applyEdit={applyEdit} />
    },
  }
}
