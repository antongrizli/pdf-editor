import { cleanup, render, screen } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import type { TextBlock } from '../api/types'
import BlockOutlines from './BlockOutlines'

afterEach(cleanup)

const make = (id: number, text: string, reasons: TextBlock['reasons'], editable = false): TextBlock => ({
  id, page: 0, revision: 1, rect: { x: 10 * id, y: 10, w: 40, h: 12 }, confidence: editable ? 1 : 0, editable, reasons,
  content: { paragraphs: [{ align: 'left', kind: { type: 'plain' }, runs: [{ text, style: {
    family: 'Calibri', cssFamily: 'Calibri', sizePt: 10, bold: false, italic: false, underline: false, color: '#000000',
  } }] }] },
  lineHeightPt: 12,
})

test('a block that can be edited by replacing it looks and reads like an ordinary editable block', () => {
  render(<BlockOutlines scale={1} onPick={vi.fn()} blocks={[make(0, 'Plain', [], true), make(1, 'Unmapped', ['sourceUnmapped'])]} />)
  const plain = screen.getByRole('button', { name: 'Plain' })
  const unmapped = screen.getByRole('button', { name: 'Unmapped' })
  expect(unmapped).not.toHaveAttribute('aria-description')
  expect(unmapped).toHaveAttribute('title', 'Unmapped')
  expect(unmapped.className).toBe(plain.className)
})

test('a block that is complex for another reason still says why and looks different', () => {
  render(<BlockOutlines scale={1} onPick={vi.fn()} blocks={[make(0, 'Plain', [], true), make(1, 'Turned', ['rotated'])]} />)
  const turned = screen.getByRole('button', { name: 'Turned' })
  expect(turned).toHaveAccessibleDescription('rotated text')
  expect(turned.className).toContain('text-outline-complex')
})
