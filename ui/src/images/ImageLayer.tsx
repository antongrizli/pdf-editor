import { useEffect, useRef, useState } from 'react'
import { listPageImages, listPageObjects, replaceForeignImage, replaceImage, reviseForeignObject, reviseImage } from '../api/ipc'
import type { DocInfo, PageObjectInfo, RectPt } from '../api/types'
import type { ApplyTextEdit } from '../textedit/useTextEditing'
import ImageAdjust from './ImageAdjust'

interface Props {
  doc: DocInfo
  page: number
  scale: number
  applyEdit: ApplyTextEdit
  ownedOnly?: boolean
  selection?: { id: string | undefined; onChange(id: string | undefined): void }
}

const MAX_IMAGE_BYTES = 25 * 1024 * 1024

/** Existing page content below the annotation hit targets. */
export default function ImageLayer({ doc, page, scale, applyEdit, selection, ownedOnly = false }: Props) {
  const surface = useRef<HTMLDivElement>(null)
  const [visible, setVisible] = useState(() => typeof IntersectionObserver === 'undefined')
  useEffect(() => {
    if (!surface.current || typeof IntersectionObserver === 'undefined') return
    const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting))
    observer.observe(surface.current)
    return () => observer.disconnect()
  }, [])
  const key = `${doc.id}:${page}:${doc.revision}:${ownedOnly}`
  const [listed, setListed] = useState<{ key: string; items: PageObjectInfo[] }>()
  const [local, setLocal] = useState<{ doc: number; page: number; id: string; revision: number }>()
  const [busy, setBusy] = useState(false)
  const inFlight = useRef(false)
  const [writes, setWrites] = useState(0)
  const chosen = selection ? selection.id : local?.doc === doc.id && local.page === page &&
    (!local.id.startsWith('foreign:') || local.revision === doc.revision) ? local.id : undefined
  const choose = selection?.onChange ?? ((id: string | undefined) =>
    setLocal(id === undefined ? undefined : { doc: doc.id, page, id, revision: doc.revision }))

  useEffect(() => {
    if (!visible || listed?.key === key) return
    let live = true
    const request = ownedOnly
      ? listPageImages(doc.id, page, doc.revision).then((images) => images.map(({ id, rect }): PageObjectInfo => ({
        id, rect, kind: 'image', ours: true, editable: true, reason: null,
      })))
      : listPageObjects(doc.id, page, doc.revision)
    void request
      .then((items) => { if (live) setListed({ key, items }) })
      .catch(() => { if (live) setListed({ key, items: [] }) })
    return () => { live = false }
  }, [doc.id, doc.revision, page, key, visible, listed?.key, ownedOnly])

  const items = visible && listed?.key === key ? listed.items : []
  const current = items.find((item) => item.id === chosen)

  useEffect(() => {
    if (!current) return
    const escape = (event: KeyboardEvent) => { if (event.key === 'Escape') choose(undefined) }
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  })

  async function write(edit: () => Promise<DocInfo>) {
    if (inFlight.current) return
    inFlight.current = true
    setBusy(true)
    try {
      await applyEdit(edit)
    } finally {
      inFlight.current = false
      setBusy(false)
      setWrites((count) => count + 1)
    }
  }

  function revise(item: PageObjectInfo, rect: RectPt | null) {
    if (!item.editable || inFlight.current) return
    if (!rect) choose(undefined)
    const { id } = item
    if (item.ours) {
      void write(() => reviseImage(doc.id, page, doc.revision, id, rect))
      return
    }
    const change = !rect ? { kind: 'delete' } as const
      : item.kind === 'path' || (rect.w === item.rect.w && rect.h === item.rect.h)
        ? { kind: 'move', dx: rect.x - item.rect.x, dy: rect.y - item.rect.y } as const
        : { kind: 'resizeImage', rect } as const
    void write(() => reviseForeignObject(doc.id, page, doc.revision, id, change))
  }

  function replace(item: PageObjectInfo, file: File) {
    if (file.size > MAX_IMAGE_BYTES) {
      void write(() => Promise.reject({ kind: 'InvalidRequest', message: 'The image is larger than 25 MB.' }))
      return
    }
    const command = item.ours ? replaceImage : replaceForeignImage
    void write(async () => command(doc.id, page, doc.revision, item.id, new Uint8Array(await file.arrayBuffer())))
  }

  // DOM paint order resolves overlap within a tier. Owned images sit over all foreign content.
  const ordered = [...items.filter((item) => !item.ours), ...items.filter((item) => item.ours)]
  return (
    <div ref={surface} className="image-layer">
      {ordered.map((item) => (
        <button
          key={item.id}
          type="button"
          className={`image-outline${item.id === chosen ? ' image-outline-selected' : ''}`}
          aria-label={item.ours ? 'Image' : `Existing ${item.kind}`}
          aria-pressed={item.id === chosen}
          style={{ left: item.rect.x * scale, top: item.rect.y * scale, width: item.rect.w * scale, height: item.rect.h * scale }}
          onClick={() => choose(item.id)}
        />
      ))}
      {current?.editable && (
        <ImageAdjust
          key={`${current.id}:${current.rect.x},${current.rect.y},${current.rect.w},${current.rect.h}:${writes}`}
          image={current}
          kind={current.kind}
          page={doc.pages[page]}
          scale={scale}
          busy={busy}
          onApply={(rect) => revise(current, rect)}
          onReplace={current.kind === 'image' ? (file) => replace(current, file) : undefined}
          onDelete={() => revise(current, null)}
        />
      )}
      {current && !current.editable && (
        <div className="annotation-bar image-bar" style={{ left: current.rect.x * scale, top: Math.max(0, current.rect.y * scale - 34) }}>
          <span className="annotation-hint">{current.reason ?? 'This object cannot be edited'}</span>
        </div>
      )}
    </div>
  )
}
