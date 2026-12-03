import type { LayoutPreview, RectPt } from '../api/types'
import './layoutPreview.css'

export const TEXT_EXCEEDS_FRAME_MESSAGE = 'The text is longer than this area and continues below it.'
export const TEXT_EXCEEDS_PAGE_MESSAGE = 'The text does not fit on the page. Shorten it or make it smaller.'

function rectStyle({ x, y, w, h }: RectPt, scale: number) {
  return { left: x * scale, top: y * scale, width: w * scale, height: h * scale }
}

export function PreviewNotices({ preview }: { preview: LayoutPreview }) {
  return preview.notices.map(({ requested, substitute, message }) => (
    <div key={JSON.stringify([requested, substitute])} role="note">{message}</div>
  ))
}

export default function OverflowMarks({ preview, original, scale }: {
  preview: LayoutPreview
  original: RectPt
  scale: number
}) {
  const { rect, overlaps, exceedsPage, overflowsFrame, notices } = preview
  const originalBottom = original.y + original.h
  const statusTop = exceedsPage ? originalBottom : Math.max(originalBottom, rect.y + rect.h)
  return (
    <div className="text-layout-marks">
      {rect.h > original.h && (
        <div aria-hidden="true" className="text-layout-outline" style={rectStyle(rect, scale)} />
      )}
      {overlaps.map((overlap, index) => (
        <div aria-hidden="true" key={index} className="overlap" style={rectStyle(overlap, scale)} />
      ))}
      {(exceedsPage || overflowsFrame || overlaps.length > 0 || notices.length > 0) && (
        <div className="text-layout-status" style={{ left: original.x * scale, top: statusTop * scale }}>
          {exceedsPage && <div role="status">{TEXT_EXCEEDS_PAGE_MESSAGE}</div>}
          {overflowsFrame && !exceedsPage && <div role="status">{TEXT_EXCEEDS_FRAME_MESSAGE}</div>}
          {overlaps.length > 0 && <div role="status">The edited text overlaps content below.</div>}
          <PreviewNotices preview={preview} />
        </div>
      )}
    </div>
  )
}
