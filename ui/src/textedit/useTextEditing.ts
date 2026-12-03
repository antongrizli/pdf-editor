import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { Editor, JSONContent } from '@tiptap/core'
import { commitScanEdit, editTextBlock, insertTextBlock, reconstructScanEdit, replaceUnmappedBlock } from '../api/ipc'
import type { DocId, DocInfo, FontNotice, RectPt, ScanEditLine, TextBlock } from '../api/types'
import { isCoreError } from '../errors'
import { BOX_DEFAULT_STYLE, blockToDoc, draftBlock, hasVisibleText, isSameContent, toPdfEditorDoc } from './blockDoc'

export type ApplyTextEdit = (
  edit: () => Promise<DocInfo>,
  onError?: (error: unknown) => boolean,
) => Promise<DocInfo | null>

interface ActiveBlock {
  doc: DocId
  page: number
  block: TextBlock
  box?: RectPt
  /** An unmapped or OCR block being replaced by a text box; its text is removed on commit. */
  replace?: boolean
  scan?: { preparationId: string; line: ScanEditLine; backgroundUrl?: string }
}

/** Blocks offered a replacement frame can be replaced by a text box. */
export function canReplace(block: TextBlock): boolean {
  const [reason, ...others] = block.reasons
  if (block.editable) return false
  if (reason === 'sourceUnmapped') return others.length === 0
  return reason === 'invisibleText' && !!block.replaceRect
    && (others.length === 0 || (others.length === 1 && others[0] === 'covered'))
}

/**
 * `busy` is true while another edit holds the edit lock (for example a multi-file insert): a
 * block opened then would go stale when that edit lands and lose what was typed, so none opens.
 */
export function useTextEditing({ doc, applyEdit, report, busy = () => false, scanPreparationId, onScanFinished }: {
  doc: DocInfo | null
  applyEdit: ApplyTextEdit
  report(error: unknown): void
  busy?: () => boolean
  scanPreparationId?: string
  onScanFinished?(): void
}) {
  const [selection, setSelection] = useState<ActiveBlock | null>(null)
  const [editor, setEditor] = useState<Editor | null>(null)
  const [noticeState, setNoticeState] = useState<{ doc: DocId; items: FontNotice[] } | null>(null)
  const [submitting, setSubmitting] = useState<ActiveBlock | null>(null)
  const inFlight = useRef<ActiveBlock | null>(null)
  const [requestScope, setRequestScope] = useState<{ doc: DocId; revision: number; preparationId: string } | null>(null)
  const reconstructing = requestScope !== null && requestScope.doc === doc?.id
    && requestScope.revision === doc.revision && requestScope.preparationId === scanPreparationId
  const scanRequest = useRef<object | null>(null)
  useLayoutEffect(() => {
    scanRequest.current = null
    return () => { scanRequest.current = null }
  }, [doc?.id, doc?.revision, scanPreparationId])
  useLayoutEffect(() => {
    const pending = inFlight.current
    if (pending?.scan && pending.scan.preparationId !== scanPreparationId) inFlight.current = null
  }, [scanPreparationId])
  const active = selection && doc && selection.doc === doc.id && selection.block.revision === doc.revision
    && (!selection.scan || selection.scan.preparationId === scanPreparationId)
    ? selection : null

  const cancel = useCallback(() => {
    inFlight.current = null
    scanRequest.current = null
    setRequestScope(null)
    setSelection(null)
    setEditor(null)
    if (active?.scan) onScanFinished?.()
  }, [active, onScanFinished])

  // A revision change that this hook's own commit did not cause (for example undo from the
  // macOS Edit menu) hides the block (`active` is null) and says why, once per block.
  const stale = selection !== null && submitting !== selection && doc !== null && selection.doc === doc.id
    && selection.block.revision !== doc.revision ? selection : null
  const reported = useRef<ActiveBlock | null>(null)
  useEffect(() => {
    if (!stale || reported.current === stale) return
    reported.current = stale
    report({ kind: 'Stale' })
  }, [stale, report])

  function open(page: number, block: TextBlock, replace = false) {
    if (!doc || block.revision !== doc.revision || active || busy() || scanRequest.current) return
    if (replace ? !canReplace(block) : !block.editable) return
    setNoticeState(null)
    // A replacement is written into a text box, which can be moved and resized like a drawn one.
    setSelection({ doc: doc.id, page, block, replace, box: replace ? block.replaceRect ?? block.rect : undefined })
  }

  function openNew(page: number, rect: RectPt) {
    if (!doc || active || submitting || busy() || scanRequest.current || page < 0 || page >= doc.pages.length) return
    setNoticeState(null)
    setSelection({ doc: doc.id, page, block: draftBlock(page, rect, doc.revision), box: rect })
  }

  async function openScan(page: number, preparationId: string, line: ScanEditLine) {
    if (!doc || active || submitting || busy() || scanRequest.current || line.reason
      || (!line.paper && !line.reconstructBackground) || preparationId !== scanPreparationId) return
    let backgroundUrl: string | undefined
    if (line.reconstructBackground) {
      const request = {}
      scanRequest.current = request
      setRequestScope({ doc: doc.id, revision: doc.revision, preparationId })
      try {
        const png = new Uint8Array(await reconstructScanEdit(preparationId, line.id))
        if (scanRequest.current !== request || busy()) return
        let bytes = ''
        for (let offset = 0; offset < png.length; offset += 8192) {
          bytes += String.fromCharCode(...png.subarray(offset, offset + 8192))
        }
        backgroundUrl = `data:image/png;base64,${btoa(bytes)}`
      } catch (error) {
        if (scanRequest.current === request) report(error)
        return
      } finally {
        if (scanRequest.current === request) {
          scanRequest.current = null
          setRequestScope(null)
        }
      }
    }
    const block = draftBlock(page, line.rect, doc.revision)
    block.id = line.id
    block.scanPatch = line.rect
    block.lineHeightPt = line.sizePt
    block.content.paragraphs[0].runs = [{ text: line.text, style: { ...BOX_DEFAULT_STYLE, sizePt: line.sizePt } }]
    setNoticeState(null)
    setSelection({ doc: doc.id, page, block, box: line.frame, scan: { preparationId, line, backgroundUrl } })
  }

  function remove() {
    if (!active || submitting) return Promise.resolve()
    if (active.box && !active.replace && !active.scan) {
      cancel()
      return Promise.resolve()
    }
    return commit({ type: 'doc', content: [{ type: 'paragraph' }] }, undefined, true)
  }

  async function commit(
    content: JSONContent,
    allow?: (content: JSONContent) => Promise<boolean>,
    force = false,
    frame?: RectPt,
  ) {
    if (!active || inFlight.current === active) return
    const drawn = active.box !== undefined && !active.replace && !active.scan
    if ((drawn && !hasVisibleText(content))
      || (!force && !drawn && !frame && isSameContent(blockToDoc(active.block), content))) {
      cancel()
      return
    }
    inFlight.current = active
    setSubmitting(active)
    try {
      if (allow && (!await allow(content) || inFlight.current !== active)) return
      let notices: FontNotice[] = []
      const next = await applyEdit(async () => {
        const serialized = toPdfEditorDoc(content)
        const result = active.scan
          ? await commitScanEdit(active.scan.preparationId, active.scan.line.id, serialized, frame)
          : active.replace
          ? await replaceUnmappedBlock(active.doc, active.page, active.block.id, active.block.revision, serialized, frame ?? active.box)
          : active.box
          ? await insertTextBlock(active.doc, active.page, active.block.revision, frame ?? active.box, serialized)
          : frame
            ? await editTextBlock(active.doc, active.page, active.block.id, active.block.revision, serialized, frame)
            : await editTextBlock(active.doc, active.page, active.block.id, active.block.revision, serialized)
        notices = result.notices
        return result.info
      }, (error) => {
        if (!isCoreError(error) || error.kind !== 'Stale') return false
        setSelection((selected) => selected === active ? null : selected)
        if (active.scan) onScanFinished?.()
        report(error)
        return true
      })
      if (next) {
        if (active.scan) onScanFinished?.()
        setSelection((selected) => selected === active ? null : selected)
        setNoticeState({ doc: active.doc, items: notices })
      }
    } finally {
      if (inFlight.current === active) inFlight.current = null
      setSubmitting((pending) => pending === active ? null : pending)
    }
  }

  return {
    reconstructing,
    active,
    // A commit leaves the previous editor in state until the next block registers its own, and
    // that one is destroyed once its component unmounts: never hand a dead editor to the UI.
    editor: active && editor && !editor.isDestroyed ? editor : null,
    notices: noticeState && doc && noticeState.doc === doc.id ? noticeState.items : [],
    submitting: active !== null && submitting === active,
    open,
    openNew,
    openScan,
    remove,
    commit,
    cancel,
    setEditor,
  }
}
