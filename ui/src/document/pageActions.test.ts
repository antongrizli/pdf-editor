import { expect, test } from 'vitest'
import type { PageInfo } from '../api/types'
import { extractDefaultPath, planPageAction } from './pageActions'

// three_pages.pdf: displayed sizes (rotation applied)
const pages: PageInfo[] = [
  { index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 },
  { index: 1, widthPt: 842, heightPt: 595, rotationDeg: 0 },
  { index: 2, widthPt: 792, heightPt: 612, rotationDeg: 90 },
]

test('delete refuses to remove every page', () => {
  expect(planPageAction('delete', [0, 1, 2], pages)).toEqual({
    kind: 'refuse',
    message: 'A document must keep at least one page.',
  })
  expect(planPageAction('delete', [1], pages)).toEqual({ kind: 'delete', pages: [1] })
})

test('rotate', () => {
  expect(planPageAction('rotateLeft', [0, 2], pages)).toEqual({ kind: 'rotate', pages: [0, 2], quarterTurns: -1 })
  expect(planPageAction('rotateRight', [1], pages)).toEqual({ kind: 'rotate', pages: [1], quarterTurns: 1 })
})

test('insert blank takes the neighbouring page size', () => {
  expect(planPageAction('insertBlankAfter', [1], pages)).toEqual({ kind: 'insertBlank', at: 2, widthPt: 842, heightPt: 595 })
  expect(planPageAction('insertBlankBefore', [0], pages)).toEqual({ kind: 'insertBlank', at: 0, widthPt: 612, heightPt: 792 })
  expect(planPageAction('insertBlankBefore', [2, 1], pages)).toEqual({ kind: 'insertBlank', at: 1, widthPt: 612, heightPt: 792 })
})

test('insert from file and extract', () => {
  expect(planPageAction('insertFromFile', [0, 2], pages)).toEqual({ kind: 'insertFromFile', at: 3 })
  expect(planPageAction('extract', [2, 0], pages)).toEqual({ kind: 'extract', pages: [0, 2] })
})

test('extractDefaultPath', () => {
  expect(extractDefaultPath('/d/Report.pdf')).toBe('/d/Report (extract).pdf')
  expect(extractDefaultPath('/d/Мой отчёт.pdf')).toBe('/d/Мой отчёт (extract).pdf')
  expect(extractDefaultPath('/d/Scan.PDF')).toBe('/d/Scan (extract).pdf')
})
