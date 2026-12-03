import { cleanup, render } from '@testing-library/react'
import { afterEach, expect, test } from 'vitest'
import type { TextTable } from '../api/types'
import TableOverlay from './TableOverlay'

afterEach(cleanup)

const table: TextTable = {
  id: 0, page: 0, revision: 1, rect: { x: 10, y: 20, w: 100, h: 40 }, rows: 2, cols: 2,
  cells: [
    { row: 0, col: 0, block: 4, rect: { x: 10, y: 20, w: 50, h: 12 } },
    { row: 0, col: 1, block: 5, rect: { x: 70, y: 20, w: 40, h: 12 } },
    { row: 1, col: 0, block: 6, rect: { x: 10, y: 48, w: 50, h: 12 } },
    { row: 1, col: 1, block: 7, rect: { x: 70, y: 48, w: 40, h: 12 } },
  ],
}

test('draws the table outline and one guide per cell, scaled, and ignores the pointer', () => {
  const { container } = render(<TableOverlay tables={[table]} scale={2} />)
  expect(container.querySelector('.table-overlay')).toHaveAttribute('aria-hidden', 'true')
  expect(container.querySelector('.table-outline')).toHaveStyle({ left: '20px', top: '40px', width: '200px', height: '80px' })
  const cells = container.querySelectorAll('.table-cell-guide')
  expect(cells).toHaveLength(4)
  expect(cells[1]).toHaveStyle({ left: '140px', top: '40px', width: '80px', height: '24px' })
})

test('marks the guide of the cell being edited', () => {
  const { container } = render(<TableOverlay tables={[table]} scale={1} activeBlock={5} />)
  const active = container.querySelectorAll('.table-cell-active')
  expect(active).toHaveLength(1)
  expect(active[0]).toHaveStyle({ left: '70px' })
})

test('renders nothing without tables', () => {
  const { container } = render(<TableOverlay tables={[]} scale={1} />)
  expect(container).toBeEmptyDOMElement()
})

test('draws a guide for an empty ruled slot without marking it active', () => {
  const withBlank = {
    ...table,
    cells: table.cells.slice(0, 3),
    emptyCellRects: [table.cells[3].rect],
  }
  const { container } = render(<TableOverlay tables={[withBlank]} scale={2} />)
  const cells = container.querySelectorAll('.table-cell-guide')
  expect(cells).toHaveLength(4)
  expect(cells[3]).toHaveStyle({ left: '140px', top: '96px', width: '80px', height: '24px' })
  expect(cells[3]).not.toHaveClass('table-cell-active')
})
