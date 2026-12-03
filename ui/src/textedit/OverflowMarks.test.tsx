import { cleanup, render, screen } from '@testing-library/react'
import { afterEach, expect, test } from 'vitest'
import type { LayoutPreview } from '../api/types'
import OverflowMarks from './OverflowMarks'

afterEach(cleanup)

const original = { x: 10, y: 20, w: 30, h: 10 }
const preview: LayoutPreview = { rect: original, overlaps: [], exceedsPage: false, overflowsFrame: false, notices: [] }

test('draws a scaled outline and overlap box and announces the overlap', () => {
  const { container } = render(<OverflowMarks original={original} scale={2} preview={{
    ...preview, rect: { ...original, h: 30 }, overlaps: [{ x: 12, y: 35, w: 28, h: 10 }],
  }} />)

  expect(container.querySelector('.text-layout-outline')).toHaveStyle({ left: '20px', top: '40px', height: '60px' })
  expect(container.querySelector('.overlap')).toHaveStyle({ left: '24px', top: '70px', width: '56px', height: '20px' })
  expect(screen.getByRole('status')).toHaveTextContent('The edited text overlaps content below.')
})

test('explains when the draft exceeds the page and shows font notices before saving', () => {
  const message = 'Font Example unavailable — substituted with Noto Sans'
  const { container } = render(<OverflowMarks original={original} scale={2} preview={{
    ...preview, exceedsPage: true, notices: [{ requested: 'Example', substitute: 'Noto Sans', message }],
  }} />)

  expect(container.querySelector('.text-layout-outline')).not.toBeInTheDocument()
  expect(screen.getByRole('status')).toHaveTextContent('The text does not fit on the page. Shorten it or make it smaller.')
  expect(screen.getByRole('note')).toHaveTextContent(message)
})

test('says when the text runs below the area, and outlines where it ends', () => {
  const { container } = render(<OverflowMarks original={original} scale={2} preview={{
    ...preview, rect: { ...original, h: 30 }, overflowsFrame: true,
  }} />)
  expect(screen.getByRole('status')).toHaveTextContent('The text is longer than this area and continues below it.')
  expect(container.querySelector('.text-layout-outline')).toHaveStyle({ height: '60px' })
})

test('stays silent about the area when the text fits it', () => {
  render(<OverflowMarks original={original} scale={2} preview={preview} />)
  expect(screen.queryByRole('status')).not.toBeInTheDocument()
})
