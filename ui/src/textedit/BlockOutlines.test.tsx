import { describe, expect, it } from 'vitest'
import type { TextBlock } from '../api/types'
import { blockReason } from './BlockOutlines'

function block(reasons: TextBlock['reasons']): TextBlock {
  return {
    id: 0,
    page: 0,
    revision: 0,
    rect: { x: 0, y: 0, w: 10, h: 10 },
    confidence: 0,
    editable: false,
    reasons,
    content: { paragraphs: [] },
    lineHeightPt: 12,
  }
}

describe('blockReason', () => {
  it('describes sourceUnmapped in plain words', () => {
    expect(blockReason(block(['sourceUnmapped']))).toBe('text the editor cannot rewrite yet')
    expect(blockReason(block(['type3Font', 'sourceUnmapped']))).toBe(
      'Type 3 font, text the editor cannot rewrite yet',
    )
  })

  it('describes duplicatedText in plain words', () => {
    expect(blockReason(block(['duplicatedText']))).toBe(
      'text drawn more than once at the same place',
    )
  })
})
