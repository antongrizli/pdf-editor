import { useCallback, useRef, useState } from 'react'
import { listPageImages, placeImage } from '../api/ipc'
import type { DocInfo, RectPt } from '../api/types'
import type { ApplyTextEdit } from '../textedit/useTextEditing'
import ImagePlacement from './ImagePlacement'
import ImageLayer from './ImageLayer'

const MAX_IMAGE_BYTES = 25 * 1024 * 1024

interface Pending {
  doc: number
  bytes: Uint8Array
  aspect: number
}

/**
 * Inserting a picture: choose a PNG or JPEG file, then click or drag on a page to place it. The browser
 * reads the picture's size (its aspect); the backend checks the format and limits.
 */
export function useImages(doc: DocInfo | null, enabled: boolean, applyEdit: ApplyTextEdit, report: (message: string) => void) {
  const [pending, setPending] = useState<Pending | null>(null)
  const [selected, setSelected] = useState<{ doc: number; page: number; id: string }>()
  const placing = useRef(false)
  const active = enabled && doc !== null && pending?.doc === doc.id

  const chooseFile = useCallback(async (file: File) => {
    if (!enabled || !doc) return
    if (file.size > MAX_IMAGE_BYTES) return report('The image is larger than 25 MB.')
    setSelected(undefined)
    try {
      const bitmap = await createImageBitmap(file)
      const { width, height } = bitmap
      bitmap.close?.()
      if (!width || !height) throw new Error('empty')
      setPending({ doc: doc.id, bytes: new Uint8Array(await file.arrayBuffer()), aspect: height / width })
    } catch {
      report('The image could not be read. Choose a PNG or JPEG file.')
    }
  }, [enabled, doc, report])

  const cancel = useCallback(() => {
    setPending(null)
    setSelected(undefined)
  }, [])

  async function place(page: number, rect: RectPt) {
    if (!doc || !pending || placing.current) return
    placing.current = true
    try {
      let inserted: string | undefined
      const next = await applyEdit(async () => {
        const before = await listPageImages(doc.id, page, doc.revision).catch(() => undefined)
        const { info } = await placeImage(doc.id, page, doc.revision, rect, pending.bytes)
        if (before) {
          const after = await listPageImages(doc.id, page, info.revision).catch(() => [])
          const known = new Set(before.map((image) => image.id))
          const added = after.filter((image) => !known.has(image.id))
          if (added.length === 1) inserted = added[0].id
        }
        return info
      })
      if (next) {
        setPending((current) => current === pending ? null : current)
        if (inserted) setSelected({ doc: next.id, page, id: inserted })
      }
    } finally {
      placing.current = false
    }
  }

  return {
    active,
    chooseFile,
    cancel,
    render(page: number, scale: number, showHandles = false, onSelectImage?: () => void) {
      if (!doc || !enabled) return null
      if (active && pending) return <ImagePlacement key={`image-placement:${page}`} page={doc.pages[page]} scale={scale}
        aspect={pending.aspect} onPlace={(rect) => void place(page, rect)} onCancel={cancel} />
      if (!showHandles) return null
      return <ImageLayer doc={doc} page={page} scale={scale} applyEdit={applyEdit} ownedOnly selection={{
        id: selected?.doc === doc.id && selected.page === page ? selected.id : undefined,
        onChange: (id) => {
          if (id) onSelectImage?.()
          setSelected(id ? { doc: doc.id, page, id } : undefined)
        },
      }} />
    },
  }
}
