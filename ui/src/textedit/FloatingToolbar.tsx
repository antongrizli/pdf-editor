import type { RectPt, TextBlock } from '../api/types'
import Icon from '../shell/icons'

interface Props {
  block: TextBlock
  previewRect: RectPt | null
  scale: number
  doneDisabled?: boolean
  /** A commit in flight can no longer be recalled, so Cancel is unavailable until it settles. */
  submitting?: boolean
  onDone(): void
  onCancel(): void
  onDelete(): void
}

/**
 * Finish, cancel or delete the open text area, as icons next to it. The formatting controls live
 * in the Edit toolbar, so they are not repeated here.
 */
export function FloatingToolbar({
  block, previewRect, scale, doneDisabled = false, submitting = false, onDone, onCancel, onDelete,
}: Props) {
  const gap = 14
  const blockTop = block.rect.y * scale
  const above = blockTop >= 48
  const extent = previewRect ?? block.rect
  const top = above ? blockTop - gap : (extent.y + extent.h) * scale + gap

  return (
    <div
      className="text-floating-toolbar"
      data-text-toolbar=""
      role="toolbar"
      aria-label="Text actions"
      style={{
        left: block.rect.x * scale,
        top,
        transform: above ? 'translateY(-100%)' : undefined,
      }}
    >
      <div className="text-floating-actions">
        <button className="icon-btn text-floating-done" type="button" aria-label="Done" title="Done (⌘↩)"
          disabled={doneDisabled} onClick={onDone}>
          <Icon name="check" />
        </button>
        <button className="icon-btn" type="button" aria-label="Cancel" title="Cancel (Esc)"
          disabled={submitting} onClick={onCancel}>
          <Icon name="x" />
        </button>
        <button className="icon-btn" type="button" aria-label="Delete text block" title="Delete text block"
          disabled={submitting} onClick={onDelete}>
          <Icon name="trash-2" />
        </button>
      </div>
    </div>
  )
}
