import { useEffect, useRef, useState } from 'react'
import type { PointerEvent as ReactPointerEvent } from 'react'
import { addFreeText, addInk, addMarkup, addNote, addShape, deleteAnnotation, listAnnotations, selectText, updateAnnotation } from '../api/ipc'
import type { AnnotationInfo, AnnotationPatch, DocInfo, RectPt, ShapeSpec } from '../api/types'
import type { ApplyTextEdit } from '../textedit/useTextEditing'
import ImageLayer from '../images/ImageLayer'
import AnnotationAdjust from './AnnotationAdjust'
import AnnotationTextEditor from './AnnotationTextEditor'
import InkLayer from './InkLayer'
import NoteMarker from './NoteMarker'
import ShapeGesture from './ShapeGesture'
import { FREE_TEXT_SIZE, INK_WIDTH, isShape, isTextMarkup, MIN_FREE_TEXT } from './markupTools'
import type { MarkupTool, Rgb } from './markupTools'

interface Props {
  doc: DocInfo
  page: number
  scale: number
  tool: MarkupTool
  readOnly?: boolean
  showNotes?: boolean
  color: Rgb
  shapeWidth?: number
  shapeFill?: Rgb
  selection?: { id: number | string | undefined; onChange(id: number | string | undefined): void }
  applyEdit: ApplyTextEdit
}

type Point = [number, number]

function boxFrom(a: Point, b: Point): RectPt {
  return { x: Math.min(a[0], b[0]), y: Math.min(a[1], b[1]), w: Math.abs(a[0] - b[0]), h: Math.abs(a[1] - b[1]) }
}

function typing(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null
  return !!el && (el.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName))
}

/**
 * The markup layer of one page: with a markup tool, a drag selects text (the backend returns one
 * rectangle per line) and releasing adds the annotation as one edit; in select mode the page's
 * existing annotations can be chosen and deleted.
 */
export default function MarkupLayer({ doc, page, scale, tool, readOnly = false, showNotes = true, color, shapeWidth = 2, shapeFill, selection, applyEdit }: Props) {
  const key = `${doc.id}:${doc.revision}:${page}`
  const [listed, setListed] = useState<{ key: string; items: AnnotationInfo[] }>()
  // A choice belongs to one page state and tool; any other key means nothing is chosen.
  const [choice, setChoice] = useState<{ key: string; id: number | string; revision: number }>()
  // The choice survives edits to that annotation (a new revision), not a different page or tool.
  const choiceKey = `${doc.id}:${page}:${tool}`
  const selected = selection ? selection.id : choice?.key === choiceKey &&
    (typeof choice.id !== 'string' || !choice.id.startsWith('foreign:') || choice.revision === doc.revision)
    ? choice.id : undefined
  const setSelected = selection?.onChange ?? ((id: number | string | undefined) => setChoice(id === undefined ? undefined : { key: choiceKey, id, revision: doc.revision }))
  const [rects, setRects] = useState<RectPt[]>([])
  const drag = useRef<{ from: Point; to: Point } | null>(null)
  const wanted = useRef<{ from: Point; to: Point } | null>(null)
  const querying = useRef(false)
  const pending = useRef(false)
  const [busy, setBusy] = useState(false)
  // Bumped after every write so the handles start again from the annotation, whatever the outcome.
  const [writes, setWrites] = useState(0)
  const surface = useRef<HTMLDivElement>(null)
  const down = useRef<Point | null>(null)
  const [draft, setDraft] = useState<RectPt | null>(null)
  const [note, setNote] = useState<Point | null>(null)
  const [freeBox, setFreeBox] = useState<RectPt | null>(null)
  const editorOpen = note !== null || freeBox !== null

  const notesOnPage = (tool === null || tool === 'note') && showNotes
  const needsListing = notesOnPage || tool === 'select' || selected !== undefined
  useEffect(() => {
    if (!needsListing) return
    let live = true
    void listAnnotations(doc.id, page, doc.revision)
      .then((items) => { if (live) setListed({ key, items }) })
      .catch(() => { if (live) setListed({ key, items: [] }) })
    return () => { live = false }
  }, [doc.id, doc.revision, page, needsListing, key])

  const items = listed?.key === key ? listed.items : []
  const current = items.find((item) => item.id === selected)

  function remove() {
    if (!current || pending.current) return
    const id = current.id
    setSelected(undefined)
    void applyEdit(() => deleteAnnotation(doc.id, page, doc.revision, id))
  }

  useEffect(() => {
    if (!current) return
    const onKey = (event: KeyboardEvent) => {
      if (typing(event.target)) return
      if (!readOnly && (event.key === 'Delete' || event.key === 'Backspace')) {
        event.preventDefault()
        remove()
      } else if (event.key === 'Escape') {
        setSelected(undefined)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  })

  function point(event: ReactPointerEvent): Point {
    const box = surface.current?.getBoundingClientRect()
    return [(event.clientX - (box?.left ?? 0)) / scale, (event.clientY - (box?.top ?? 0)) / scale]
  }

  /** Asks for the newest selection only; a result for an older drag position is dropped. */
  async function pump() {
    if (querying.current) return
    querying.current = true
    try {
      while (wanted.current) {
        const { from, to } = wanted.current
        wanted.current = null
        const selection = await selectText(doc.id, page, from, to).catch(() => null)
        if (drag.current) setRects(selection?.rects ?? [])
      }
    } finally {
      querying.current = false
    }
  }

  function onDown(event: ReactPointerEvent) {
    if (event.button !== 0 || pending.current || editorOpen || event.target !== event.currentTarget) return
    if (tool === 'note' || tool === 'freetext') {
      event.preventDefault()
      surface.current?.setPointerCapture?.(event.pointerId)
      down.current = point(event)
      return
    }
    if (!isTextMarkup(tool)) return
    event.preventDefault()
    surface.current?.setPointerCapture?.(event.pointerId)
    const start = point(event)
    drag.current = { from: start, to: start }
    wanted.current = drag.current
    void pump()
  }

  function onMove(event: ReactPointerEvent) {
    if (tool === 'freetext' && down.current) {
      setDraft(boxFrom(down.current, point(event)))
      return
    }
    if (!drag.current) return
    drag.current = { from: drag.current.from, to: point(event) }
    wanted.current = drag.current
    void pump()
  }

  async function onUp(event: ReactPointerEvent) {
    if (tool === 'note' || tool === 'freetext') {
      const start = down.current
      down.current = null
      setDraft(null)
      if (!start) return
      if (tool === 'note') {
        setSelected(undefined)
        setNote(start)
      } else {
        const box = boxFrom(start, point(event))
        if (box.w >= MIN_FREE_TEXT.w && box.h >= MIN_FREE_TEXT.h) setFreeBox(box)
      }
      return
    }
    const finished = drag.current
    if (!finished || !isTextMarkup(tool)) return
    drag.current = null
    wanted.current = null
    const end = point(event)
    pending.current = true
    try {
      const selection = await selectText(doc.id, page, finished.from, end).catch(() => null)
      setRects([])
      if (!selection || selection.rects.length === 0) return
      const kind = tool
      await applyEdit(async () => (await addMarkup(doc.id, page, doc.revision, { kind, color, rects: selection.rects })).info)
    } finally {
      pending.current = false
    }
  }

  function onCancel() {
    drag.current = null
    wanted.current = null
    down.current = null
    setRects([])
    setDraft(null)
  }

  /** Runs one write; pointer input is ignored until it returns. */
  async function write(edit: () => Promise<DocInfo>) {
    pending.current = true
    setBusy(true)
    try {
      await applyEdit(edit)
    } finally {
      pending.current = false
      setBusy(false)
      setWrites((count) => count + 1)
    }
  }

  function saveNote(point: Point, contents: string) {
    setNote(null)
    writeAndSelect(async () => (await addNote(doc.id, page, doc.revision, { point, contents, color })).info)
  }

  function saveFreeText(rect: RectPt, contents: string) {
    setFreeBox(null)
    void write(async () => (await addFreeText(doc.id, page, doc.revision, { rect, contents, color, fontSize: FREE_TEXT_SIZE })).info)
  }

  function applyPatch(id: number, patch: AnnotationPatch) {
    if (pending.current) return
    void write(() => updateAnnotation(doc.id, page, doc.revision, id, patch))
  }

  function saveInk(strokes: Point[][]) {
    void write(async () => (await addInk(doc.id, page, doc.revision, { strokes, color, width: INK_WIDTH })).info)
  }

  function saveShape(spec: ShapeSpec) {
    writeAndSelect(async () => (await addShape(doc.id, page, doc.revision, spec)).info)
  }

  function writeAndSelect(edit: () => Promise<DocInfo>) {
    if (pending.current) return
    void write(async () => {
      const before = await listAnnotations(doc.id, page, doc.revision).catch(() => undefined)
      const info = await edit()
      if (!before) return info
      const after = await listAnnotations(doc.id, page, info.revision).catch(() => [])
      const ids = new Set(before.map((item) => item.id))
      const created = after.filter((item) => !ids.has(item.id))
      if (created.length === 1) setSelected(created[0].id)
      setListed({ key: `${info.id}:${info.revision}:${page}`, items: after })
      return info
    })
  }

  if (tool === 'ink') {
    return <InkLayer scale={scale} color={color} width={INK_WIDTH} onDone={saveInk} onCancel={() => undefined} />
  }
  const drawing = isTextMarkup(tool) || tool === 'note' || tool === 'freetext'
  const pageWidth = doc.pages[page].widthPt * scale
  const pageHeight = doc.pages[page].heightPt * scale
  const noteRect = current?.subtype === 'Text' ? current.rect : undefined
  const noteTop = noteRect ? noteRect.y * scale : 0
  const noteBottom = noteRect ? (noteRect.y + noteRect.h) * scale : 0
  const showAbove = pageHeight - noteBottom < 100 && noteTop > pageHeight - noteBottom
  const [r, g, b] = color
  return (
    <div
      ref={surface}
      className={`markup-layer${drawing ? ' markup-drawing' : ''}`}
      onPointerDown={onDown}
      onPointerMove={onMove}
      onPointerUp={(event) => void onUp(event)}
      onPointerCancel={onCancel}
    >
      {isShape(tool) && <ShapeGesture kind={tool} page={doc.pages[page]} scale={scale}
        stroke={color} width={shapeWidth} fill={shapeFill} busy={busy} onDraw={saveShape} />}
      {tool === 'select' && <ImageLayer doc={doc} page={page} scale={scale} applyEdit={applyEdit}
        selection={{ id: typeof selected === 'string' ? selected : undefined, onChange: setSelected }} />}
      {rects.map((rect, index) => (
        <div
          key={index}
          className="markup-selection"
          style={{
            left: rect.x * scale, top: rect.y * scale, width: rect.w * scale, height: rect.h * scale,
            background: `rgba(${r}, ${g}, ${b}, 0.4)`,
          }}
        />
      ))}
      {draft && (
        <div className="markup-draft" style={{ left: draft.x * scale, top: draft.y * scale, width: draft.w * scale, height: draft.h * scale }} />
      )}
      {note && (
        <AnnotationTextEditor label="Note text" initial="" allowEmpty style={{ left: note[0] * scale, top: note[1] * scale }}
          onSave={(text) => saveNote(note, text)} onCancel={() => setNote(null)} />
      )}
      {freeBox && (
        <AnnotationTextEditor label="Free text" initial="" style={{ left: freeBox.x * scale, top: freeBox.y * scale }}
          onSave={(text) => saveFreeText(freeBox, text)} onCancel={() => setFreeBox(null)} />
      )}
      {items.filter((item) => tool === 'select' || item.id === selected
        || (notesOnPage && item.subtype === 'Text')).map((item) => item.subtype === 'Text' ? (
        <NoteMarker key={`${item.id}:${key}`} rect={item.rect} page={doc.pages[page]} scale={scale}
          selected={item.id === selected}
          onClick={() => setSelected(item.id === selected ? undefined : item.id)}
          onMove={!readOnly && item.editable && !busy && !editorOpen ? (rect) => {
            setSelected(item.id)
            applyPatch(item.id, { rect })
          } : undefined} />
      ) : (
        <button
          key={item.id}
          type="button"
          className={`markup-annotation${item.id === selected ? ' markup-annotation-selected' : ''}`}
          aria-label={`${item.subtype} annotation`}
          aria-pressed={item.id === selected}
          style={{ left: item.rect.x * scale, top: item.rect.y * scale, width: item.rect.w * scale, height: item.rect.h * scale }}
          onClick={() => setSelected(item.id)}
        />
      ))}
      {noteRect && (
        <div className="annotation-note-preview" role="region" aria-label="Note contents"
          style={{ left: Math.max(4, Math.min(noteRect.x * scale, pageWidth - 244)),
            ...(showAbove ? { bottom: pageHeight - noteTop + 4 } : { top: noteBottom + 4 }) }}>
          {current?.contents || 'Empty note'}
        </div>
      )}
      {current && !readOnly && (
        <AnnotationAdjust
          key={`${current.id}:${current.rect.x},${current.rect.y},${current.rect.w},${current.rect.h}:${writes}`}
          annotation={current}
          page={doc.pages[page]}
          scale={scale}
          busy={busy}
          onApply={(patch) => applyPatch(current.id, patch)}
          onDelete={remove}
        />
      )}
    </div>
  )
}
