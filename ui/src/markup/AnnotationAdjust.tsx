import { useState } from 'react'
import type { AnnotationInfo, AnnotationPatch, RectPt } from '../api/types'
import AreaHandles from '../textedit/AreaHandles'
import AnnotationTextEditor from './AnnotationTextEditor'
import LineEndpointHandles from './LineEndpointHandles'
import ShapeStyle from './ShapeStyle'
import { PALETTE } from './markupTools'

interface Props {
  annotation: AnnotationInfo
  page: { widthPt: number; heightPt: number }
  scale: number
  /** Another edit is running: nothing is sent. */
  busy: boolean
  onApply(patch: AnnotationPatch): void
  onDelete(): void
}

const MIN_FONT = 6
const MAX_FONT = 72
const MIN_WIDTH = 0.5
const MAX_WIDTH = 20

/**
 * The chosen annotation: handles to move and resize it, a bar with the colour palette, text and
 * size controls and Delete. An annotation from another tool offers only Delete.
 */
export default function AnnotationAdjust({ annotation, page, scale, busy, onApply, onDelete }: Props) {
  const [frame, setFrame] = useState<RectPt>(annotation.rect)
  const [editing, setEditing] = useState(false)
  const { subtype, editable } = annotation
  const shape = subtype === 'Line' || subtype === 'Square' || subtype === 'Circle'
  const endpoints = subtype === 'Line' ? annotation.fromTo : undefined
  const hasText = subtype === 'Text' || subtype === 'FreeText'
  const apply = (patch: AnnotationPatch) => { if (!busy) onApply(patch) }
  const left = annotation.rect.x * scale
  const top = annotation.rect.y * scale
  const barStyle = subtype === 'Text' && top >= 64
    ? { left, bottom: page.heightPt * scale - top + 6 }
    : { left, top: Math.max(0, top - 34) }

  if (!editable) {
    return (
      <div className="annotation-bar" style={barStyle}>
        <span className="annotation-hint">Made by another tool; it can only be deleted.</span>
        <button type="button" aria-label="Delete annotation" onClick={onDelete}>Delete</button>
      </div>
    )
  }
  const size = annotation.fontSize
  const width = annotation.lineWidth
  return (
    <>
      {subtype !== 'Text' && <AreaHandles
        frame={frame}
        page={page}
        scale={scale}
        minLinePt={shape ? 0.5 : 8}
        minWidthPt={shape ? 0.5 : undefined}
        label="Annotation"
        moveOnly={!!endpoints}
        onChange={setFrame}
        onCommit={(next) => apply({ rect: next })}
        onCancelDrag={() => setFrame(annotation.rect)}
      />}
      {endpoints && <LineEndpointHandles endpoints={endpoints} page={page} scale={scale} busy={busy}
        onCommit={(fromTo) => apply({ fromTo })} />}
      <div className="annotation-bar" style={barStyle}>
        <div className="markup-palette" role="group" aria-label="Annotation colour">
          {PALETTE.map(({ name, rgb }) => (
            <button key={name} type="button" className="markup-swatch" aria-label={name} disabled={busy}
              aria-pressed={!!annotation.color && rgb.every((v, i) => v === annotation.color?.[i])}
              style={{ background: `rgb(${rgb.join(',')})` }} onClick={() => apply({ color: rgb })} />
          ))}
        </div>
        {hasText && <button type="button" disabled={busy} onClick={() => setEditing(true)}>Edit text</button>}
        {size !== null && (
          <>
            <button type="button" disabled={busy || size <= MIN_FONT} onClick={() => apply({ fontSize: Math.max(MIN_FONT, size - 2) })}>Smaller text</button>
            <button type="button" disabled={busy || size >= MAX_FONT} onClick={() => apply({ fontSize: Math.min(MAX_FONT, size + 2) })}>Larger text</button>
          </>
        )}
        {width !== null && (
          <>
            <button type="button" disabled={busy || width <= MIN_WIDTH} onClick={() => apply({ width: Math.max(MIN_WIDTH, width - 1) })}>Thinner line</button>
            <button type="button" disabled={busy || width >= MAX_WIDTH} onClick={() => apply({ width: Math.min(MAX_WIDTH, width + 1) })}>Thicker line</button>
          </>
        )}
        {(subtype === 'Square' || subtype === 'Circle') && <ShapeStyle closed fill={annotation.fill ?? undefined}
          disabled={busy} onFill={(fill) => apply(fill ? { fill } : { noFill: true })} />}
        <button type="button" aria-label="Delete annotation" disabled={busy} onClick={onDelete}>Delete</button>
      </div>
      {editing && (
        <AnnotationTextEditor
          label={subtype === 'Text' ? 'Note text' : 'Free text'}
          initial={annotation.contents}
          allowEmpty={subtype === 'Text'}
          style={{ left: annotation.rect.x * scale, top: (annotation.rect.y + annotation.rect.h) * scale + 4 }}
          onSave={(text) => { setEditing(false); apply({ contents: text }) }}
          onCancel={() => setEditing(false)}
        />
      )}
    </>
  )
}
