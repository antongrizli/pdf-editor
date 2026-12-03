import { cleanup, render, screen } from '@testing-library/react'
import { afterEach, expect, test } from 'vitest'
import StatusBar, { countWords } from './StatusBar'

afterEach(cleanup)

const base = { page: 2, pageCount: 12, zoom: 1.25, words: null, dirty: false, busy: null }

test('shows the page, zoom and saved state', () => {
  render(<StatusBar {...base} />)
  expect(screen.getByText('Page 3 of 12')).toBeInTheDocument()
  expect(screen.getByText('125%')).toBeInTheDocument()
  expect(screen.getByText('All changes saved')).toBeInTheDocument()
})

test('says when there are unsaved changes', () => {
  render(<StatusBar {...base} dirty />)
  expect(screen.getByText('Unsaved changes')).toBeInTheDocument()
})

test('shows a word count only for an open text area, with the right plural', () => {
  const { rerender } = render(<StatusBar {...base} />)
  expect(screen.queryByText(/word/)).not.toBeInTheDocument()
  rerender(<StatusBar {...base} words={1} />)
  expect(screen.getByText('1 word')).toBeInTheDocument()
  rerender(<StatusBar {...base} words={42} />)
  expect(screen.getByText('42 words')).toBeInTheDocument()
  rerender(<StatusBar {...base} words={0} />)
  expect(screen.getByText('0 words')).toBeInTheDocument()
})

test('announces background work in a polite live region', () => {
  render(<StatusBar {...base} busy="Compressing…" />)
  expect(screen.getByText('Compressing…')).toHaveAttribute('aria-live', 'polite')
})

test('without a document it shows nothing about pages', () => {
  render(<StatusBar {...base} pageCount={0} />)
  expect(screen.queryByText(/Page /)).not.toBeInTheDocument()
})

test('countWords splits on any whitespace and ignores empty text', () => {
  expect(countWords('')).toBe(0)
  expect(countWords('  \n ')).toBe(0)
  expect(countWords('one  two\nthree\tfour')).toBe(4)
})
