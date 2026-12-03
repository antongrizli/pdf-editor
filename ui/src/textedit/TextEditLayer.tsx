import type { JSONContent } from '@tiptap/core'
import ScanRecognitionRetry from './ScanRecognitionRetry'
import BoxDrawLayer from './BoxDrawLayer'
import { previewScanEdit, previewTextBox, previewTextLayout } from '../api/ipc'
import { blockToDoc, isSameContent, toPdfEditorDoc } from './blockDoc'
import AreaHandles from './AreaHandles'
import TableOverlay from './TableOverlay'
import { useTextTables } from './useTextTables'
import { clampFrame } from './frameGeometry'
import OverflowMarks from './OverflowMarks'
import { useLayoutPreview } from './useLayoutPreview'
import { FloatingToolbar } from './FloatingToolbar'
import { useFontFamilies } from './useFontFamilies'
import { useCallback, useEffect, useMemo, useState } from 'react'
import type { DocInfo, LayoutPreview, RectPt, ScanEditPreparation, TextBlock } from '../api/types'
import BlockEditor from './BlockEditor'
import BlockOutlines, { blockReason } from './BlockOutlines'
import { useTextBlocks } from './useTextBlocks'
import { canReplace, useTextEditing } from './useTextEditing'
import type { ApplyTextEdit } from './useTextEditing'

export function useTextEditLayer({ doc, currentPage, enabled, applyEdit, report, busy = () => false, scan, onScanFinished, onScanBlock }: {
  doc: DocInfo | null
  currentPage: number
  enabled: boolean
  applyEdit: ApplyTextEdit
  report(error: unknown): void
  /** True while another edit holds the edit lock: picking a block and drawing a box do nothing. */
  busy?: () => boolean
  onScanBlock?(page: number): boolean
  scan?: ScanEditPreparation
  onScanFinished?(): void
}) {
  const [boxDoc, setBoxDoc] = useState<{ id: number; revision: number }>()
  // Text editing is on whenever the window is in Editing mode on the Edit tab (`enabled`).
  const textMode = enabled && !!doc
  const [complex, setComplex] = useState<{ doc: number; block: TextBlock } | null>(null)
  const blocks = useTextBlocks(doc, currentPage, textMode, report)
  const tables = useTextTables(doc, currentPage, textMode)
  const editing = useTextEditing({ doc: textMode ? doc : null, applyEdit, report, busy, scanPreparationId: scan?.preparationId, onScanFinished })
  const families = useFontFamilies(textMode)
  const boxTool = textMode && !scan && boxDoc?.id === doc?.id && boxDoc?.revision === doc?.revision
  const selection = editing.active
  const [scanInspection, setScanInspection] = useState<{ preparationId: string; id: number; reason: string }>()

  // One window listener for the whole tool, however many pages show a draw layer.
  useEffect(() => {
    if (!boxTool) return
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      event.stopPropagation()
      setBoxDoc(undefined)
    }
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  }, [boxTool])
  const [draft, setDraft] = useState<{ selection: NonNullable<typeof selection>; raw: JSONContent; ipc: JSONContent }>()
  const [immediate, setImmediate] = useState<{ draft: NonNullable<typeof draft>; preview: LayoutPreview }>()
  const currentDraft = draft?.selection === selection ? draft : undefined
  // Where the user dragged the active area to; absent until they do, and per selection.
  const [frameDraft, setFrameDraft] = useState<{ selection: NonNullable<typeof selection>; frame: RectPt }>()
  const userFrame = frameDraft?.selection === selection ? frameDraft.frame : undefined
  const baseRect = selection ? selection.box ?? selection.block.rect : undefined
  // A table cell is laid out in the room its column gives it once its text changes, so a longer
  // entry wraps inside the column instead of running into the next cell. It is never dragged.
  const cell = selection && !selection.box
    ? tables.get(selection.page)?.flatMap((table) => table.cells).find((c) => c.block === selection.block.id)
    : undefined
  const cellEdited = selection !== null && cell !== undefined && currentDraft !== undefined
    && !isSameContent(blockToDoc(selection.block), currentDraft.raw)
  // The text keeps its place (a ruled cell can start well left of right-aligned text) and may grow to
  // the right edge of the room the cell has, but not taller: a second line would run into the next row.
  const cellFrame = cellEdited && selection
    ? {
      x: selection.block.rect.x,
      y: selection.block.rect.y,
      w: Math.max(selection.block.rect.w, cell.rect.x + cell.rect.w - selection.block.rect.x),
      h: selection.block.rect.h,
    }
    : undefined
  const frame = userFrame ?? cellFrame
  // A drag previews the unedited text until the user types something else.
  const unedited = useMemo(() => (selection ? toPdfEditorDoc(blockToDoc(selection.block)) : null), [selection])
  const chars = currentDraft ? countTextCharacters(currentDraft.ipc) : 0
  const tooLong = chars > MAX_BLOCK_CHARS
  const previewContent = tooLong ? null : currentDraft?.ipc ?? (frame ? unedited : null)
  const debounced = useLayoutPreview(selection, previewContent, doc?.id ?? null, frame)

  function changeFrame(next: RectPt) {
    if (!selection || !baseRect) return
    const unchanged = (['x', 'y', 'w', 'h'] as const).every((key) => Math.abs(next[key] - baseRect[key]) < 0.01)
    setFrameDraft(unchanged ? undefined : { selection, frame: next })
  }
  const rawPreview = immediate?.draft === currentDraft ? immediate?.preview ?? debounced : debounced
  // The text being replaced is still in the file while the new text is previewed: it is not an overlap.
  const preview = rawPreview && selection?.replace
    ? { ...rawPreview, overlaps: rawPreview.overlaps.filter((o) => !(['x', 'y', 'w', 'h'] as const)
      .every((key) => Math.abs(o[key] - selection.block.rect[key]) < 0.5)) }
    : rawPreview

  function updateDraft(raw: JSONContent) {
    if (selection) setDraft({ selection, raw, ipc: toPdfEditorDoc(raw) })
  }

  async function allowCommit(raw: JSONContent) {
    if (!selection) return false
    // While a frame is being dragged the shown preview may be from an earlier frame, so a frame
    // is always checked afresh.
    if (!frame && currentDraft && preview && isSameContent(currentDraft.raw, raw)) {
      return !preview.exceedsPage && !((cell || selection.scan) && preview.overflowsFrame)
    }
    const ipc = toPdfEditorDoc(raw)
    if (countTextCharacters(ipc) > MAX_BLOCK_CHARS) return false
    try {
      const checked = await (selection.scan
        ? previewScanEdit(selection.scan.preparationId, selection.scan.line.id, ipc, frame)
        : selection.box
        ? previewTextBox(selection.doc, selection.page, selection.block.revision, frame ?? selection.box, ipc)
        : frame
          ? previewTextLayout(selection.doc, selection.page, selection.block.id, selection.block.revision, ipc, frame)
          : previewTextLayout(selection.doc, selection.page, selection.block.id, selection.block.revision, ipc))
      if (!checked.exceedsPage && !((cell || selection.scan) && checked.overflowsFrame)) return true
      const checkedDraft = { selection, raw, ipc }
      setDraft(checkedDraft)
      setImmediate({ draft: checkedDraft, preview: checked })
      return false
    } catch {
      // The edit command is authoritative and reports validation and engine errors.
      return true
    }
  }

  const inspected = textMode && complex && doc && complex.doc === doc.id && complex.block.revision === doc.revision
    ? complex.block : undefined

  function select(block: TextBlock) {
    if (scan || editing.active || !doc || busy()) return
    // A rotated invisible OCR block can still be re-recognized from the scan.
    if (block.reasons.includes('invisibleText') && onScanBlock?.(block.page)) return
    // A block whose text cannot be rewritten in place is still edited: it opens like any other and
    // is replaced by a text box at the same place when the edit is committed. Only blocks that are
    // complex for another reason explain why they cannot be edited.
    const replace = !block.editable && canReplace(block)
    setComplex(block.editable || replace ? null : { doc: doc.id, block })
    if (block.editable || replace) editing.open(block.page, block, replace)
  }

  // The panel edits the same frame the handles drag, kept on the page.
  const activeFrame = selection && baseRect && !cell ? userFrame ?? baseRect : null
  // Where the open area is drawn: the dragged frame, or for a replacement the box it is written into.
  const area = frame ?? (selection?.replace || selection?.scan ? selection.box : undefined)
  function setFrame(next: RectPt) {
    const size = selection && doc?.pages[selection.page]
    if (selection && size) changeFrame(clampFrame(next, size, selection.block.lineHeightPt))
  }

  const { cancel } = editing
  const clear = useCallback(() => {
    cancel()
    setComplex(null)
    setBoxDoc(undefined)
  }, [cancel])

  return {
    textMode,
    activeFrame,
    setFrame,
    boxTool,
    toggleBoxTool() {
      if (!doc || editing.active) return
      clear()
      setBoxDoc(boxTool ? undefined : { id: doc.id, revision: doc.revision })
    },
    editing: editing.active !== null,
    editor: editing.editor,
    families,
    cancel: clear,
    status: <>
      {selection?.scan && editing.editor && <ScanRecognitionRetry
        key={`${selection.scan.preparationId}:${selection.scan.line.id}`}
        preparationId={selection.scan.preparationId} lineId={selection.scan.line.id}
        disabled={!!editing.submitting}
        onPick={(text) => editing.editor?.chain().focus().selectAll().insertContent({ type: 'text', text }).run()}
      />}
      {inspected && <div className="text-inspection-status" role="status">
        This block can’t be edited in place ({blockReason(inspected)}).
      </div>}
      {!selection && scanInspection && scanInspection.preparationId === scan?.preparationId
        && <div className="text-inspection-status" role="status">{scanInspection.reason}</div>}
      {editing.reconstructing && <div className="text-inspection-status" role="status">Reconstructing the scan background on this Mac…</div>}
      {selection?.scan?.backgroundUrl && <div className="text-inspection-status" role="status">Previewing the reconstructed background.</div>}
      {selection?.block.scanPatch && !selection.scan?.backgroundUrl &&
        <div className="text-inspection-status" role="status">Applying this edit covers the highlighted area of the scan.</div>}
      {editing.notices.length > 0 && <div className="banner" role="status">
        <span>{editing.notices.map(({ message }) => message).join(' ')}</span>
      </div>}
    </>,
    renderOverlay: textMode ? (page: number, scale: number) => {
      const active = editing.active?.page === page ? editing.active.block : undefined
      const patch = active?.scanPatch
      const paper = active ? selection?.scan?.line.paper : null
      const near = Math.abs(page - currentPage) <= 1
      const nearby = near && !scan ? blocks.get(page) : undefined
      return <>
        {patch && <div className="ocr-scan-patch" aria-hidden="true" style={{
          left: patch.x * scale, top: patch.y * scale, width: patch.w * scale, height: patch.h * scale,
          backgroundColor: paper ? `rgb(${paper.join(',')})` : undefined,
          backgroundImage: selection?.scan?.backgroundUrl ? `url(${selection.scan.backgroundUrl})` : undefined,
          backgroundSize: '100% 100%',
        }} />}
        {boxTool && near && !editing.active && doc?.pages[page] && <BoxDrawLayer
          page={doc.pages[page]} scale={scale}
          onBox={(rect) => {
            if (busy()) { // keep the tool on; nothing opens while another edit is applied
              report('An edit is still being applied — try again in a moment.')
              return
            }
            editing.openNew(page, rect)
            setBoxDoc(undefined)
          }}
        />}
        {scan && page === currentPage && !editing.active && <div className="text-outlines" role="group" aria-label="Recognized scan lines">
          {scan.lines.map((line) => {
            const { x, y, w, h } = line.rect
            const readOnly = line.reason ?? (!line.paper && !line.reconstructBackground ? 'The paper colour could not be sampled.' : undefined)
            return <button
              className={`text-outline${readOnly ? ' text-outline-complex' : ''}`}
              key={line.id} type="button" aria-label={line.text} aria-description={readOnly}
              aria-pressed={scanInspection?.preparationId === scan.preparationId && scanInspection.id === line.id}
              disabled={editing.reconstructing}
              title={readOnly ? `${line.text} — ${readOnly}` : line.text}
              style={{ left: x * scale, top: y * scale, width: w * scale, height: h * scale }}
              onClick={() => {
                if (readOnly) setScanInspection({ preparationId: scan.preparationId, id: line.id, reason: readOnly })
                else void editing.openScan(page, scan.preparationId, line)
              }}
            />
          })}
        </div>}
        {!scan && near && tables.get(page) ? <TableOverlay tables={tables.get(page) ?? []} scale={scale} activeBlock={cell ? active?.id : undefined} /> : null}
        {nearby?.length ? <BlockOutlines
          blocks={nearby}
          scale={scale}
          activeId={active?.id ?? (inspected?.page === page ? inspected.id : undefined)}
          onPick={select}
        /> : null}
        {active && editing.editor && <FloatingToolbar
          block={area ? { ...active, rect: area } : active} previewRect={preview?.rect ?? null} scale={scale}
          doneDisabled={editing.submitting || tooLong || preview?.exceedsPage || ((cell !== undefined || !!selection?.scan) && preview?.overflowsFrame)} submitting={editing.submitting}
          onDelete={() => void editing.remove()}
          onCancel={editing.cancel}
          onDone={() => {
            if (editing.editor) void editing.commit(editing.editor.getJSON(), allowCommit, false, frame)
          }}
        />}
        {active && tooLong && <div className="text-layout-marks">
          <div role="status" className="text-layout-status" style={{
            left: (area ?? active.rect).x * scale,
            top: ((area ?? active.rect).y + (area ?? active.rect).h) * scale,
          }}>
            A text block can contain up to 10,000 characters. Remove {chars - MAX_BLOCK_CHARS} to apply this edit.
          </div>
        </div>}
        {active && preview && !tooLong && <OverflowMarks preview={preview} original={area ?? active.rect} scale={scale} />}
        {active && !cell && doc?.pages[page] && !editing.submitting && <AreaHandles
          frame={frame ?? baseRect ?? active.rect} page={doc.pages[page]} scale={scale}
          minLinePt={active.lineHeightPt} onChange={changeFrame} onCancelDrag={() => undefined}
        />}
        {active && <BlockEditor key={`${page}:${active.id}:${active.revision}`} block={active} scale={scale}
          frame={area} submitting={editing.submitting} commitOnOutsideClick={!selection?.scan} onReady={editing.setEditor}
          onChange={updateDraft}
          onCommit={(content) => void editing.commit(content, allowCommit, false, frame)} onCancel={editing.cancel}
        />}
      </>
    } : undefined,
  }
}

// Match the character count in pdf-core's ProseMirror parser.
const MAX_BLOCK_CHARS = 10_000

function countTextCharacters(node: JSONContent): number {
  const ownText = node.text ? Array.from(node.text.normalize('NFC')).length : 0
  return (node.content ?? []).reduce((total, child) => total + countTextCharacters(child), ownText)
}
