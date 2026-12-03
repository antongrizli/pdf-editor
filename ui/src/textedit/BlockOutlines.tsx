import type { ComplexReason, TextBlock } from '../api/types'
import { canReplace } from './useTextEditing'

const descriptions: Record<ComplexReason, string> = {
  rotated: 'rotated text',
  skewed: 'skewed text',
  type3Font: 'Type 3 font',
  inFormXObject: 'text inside a form object',
  invisibleText: 'invisible OCR text',
  clipped: 'clipped text',
  covered: 'partly covered',
  columnGaps: 'column layout',
  tableLike: 'table',
  nonFillRender: 'nonstandard text rendering',
  sourceUnmapped: 'text the editor cannot rewrite yet',
  duplicatedText: 'text drawn more than once at the same place',
}

export function blockReason(block: TextBlock): string {
  return block.reasons.map((reason) => descriptions[reason]).join(', ')
}

export default function BlockOutlines({ blocks, scale, activeId, onPick }: {
  blocks: TextBlock[]
  scale: number
  activeId?: number
  onPick(block: TextBlock): void
}) {
  return (
    <div className="text-outlines" role="group" aria-label="Text blocks">
      {blocks.map((block) => {
        const { x, y, w, h } = block.rect
        const sample = block.content.paragraphs.flatMap((p) => p.runs.map(({ text }) => text)).join(' ').trim()
        const excerpt = sample.length > 100 ? `${sample.slice(0, 100)}…` : sample
        // A block that is edited by replacing it is, to the user, an ordinary editable block.
        const plain = block.editable || canReplace(block)
        const reason = plain ? '' : blockReason(block)
        return (
          <button
            className={`text-outline${plain ? '' : ' text-outline-complex'}`}
            key={block.id}
            type="button"
            aria-label={excerpt}
            aria-description={reason || undefined}
            aria-pressed={activeId === block.id}
            title={reason ? `${excerpt} (${reason})` : excerpt}
            style={{ left: x * scale, top: y * scale, width: w * scale, height: h * scale }}
            onClick={() => onPick(block)}
          />
        )
      })}
    </div>
  )
}
