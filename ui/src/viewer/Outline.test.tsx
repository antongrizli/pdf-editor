import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import type { OutlineItem } from '../api/types'
import Outline from './Outline'

const items: OutlineItem[] = [
  { title: 'Chapter 1', page: 0, children: [{ title: 'Section 1.1', page: 1, children: [] }] },
  { title: 'Глава 3', page: 2, children: [] },
  { title: 'Gone', page: null, children: [] },
]

afterEach(cleanup)

test('renders a tree and navigates', async () => {
  const onNavigate = vi.fn()
  render(<Outline items={items} onNavigate={onNavigate} />)
  expect(screen.getByRole('tree', { name: 'Document outline' })).toBeInTheDocument()
  await userEvent.click(screen.getByText('Глава 3'))
  expect(onNavigate).toHaveBeenCalledWith(2)
})

test('nested items expand', async () => {
  const onNavigate = vi.fn()
  render(<Outline items={items} onNavigate={onNavigate} />)
  expect(screen.getByRole('treeitem', { name: 'Chapter 1' })).toHaveAttribute('aria-expanded', 'true')
  expect(screen.getByRole('treeitem', { name: 'Section 1.1' })).toHaveAttribute('aria-level', '2')
  await userEvent.click(screen.getByText('Section 1.1'))
  expect(onNavigate).toHaveBeenCalledWith(1)
  await userEvent.click(document.querySelector('[data-label="Collapse Chapter 1"]')!)
  expect(screen.queryByText('Section 1.1')).not.toBeInTheDocument()
  expect(onNavigate).toHaveBeenCalledTimes(1)
})

test('items without a page are disabled', async () => {
  const onNavigate = vi.fn()
  render(<Outline items={items} onNavigate={onNavigate} />)
  await userEvent.click(screen.getByText('Gone'))
  expect(onNavigate).not.toHaveBeenCalled()
  expect(screen.getByRole('treeitem', { name: 'Gone' })).toHaveAttribute('aria-disabled', 'true')
})

test('empty outline message', () => {
  render(<Outline items={[]} onNavigate={() => {}} />)
  expect(screen.getByText('This document has no outline.')).toBeInTheDocument()
})

test('titles are rendered as text, not HTML', () => {
  render(<Outline items={[{ title: '<img src=x onerror=alert(1)>', page: 0, children: [] }]} onNavigate={() => {}} />)
  expect(document.querySelector('img')).toBeNull()
  expect(screen.getByText('<img src=x onerror=alert(1)>')).toBeInTheDocument()
})

test('keyboard: arrows move, Enter navigates, left/right collapse/expand', async () => {
  const onNavigate = vi.fn()
  render(<Outline items={items} onNavigate={onNavigate} />)
  const first = screen.getByRole('treeitem', { name: 'Chapter 1' })
  first.focus()
  await userEvent.keyboard('{ArrowDown}')
  expect(screen.getByRole('treeitem', { name: 'Section 1.1' })).toHaveFocus()
  await userEvent.keyboard('{Enter}')
  expect(onNavigate).toHaveBeenCalledWith(1)
  await userEvent.keyboard('{ArrowLeft}') // to parent
  expect(first).toHaveFocus()
  await userEvent.keyboard('{ArrowLeft}') // collapse
  expect(first).toHaveAttribute('aria-expanded', 'false')
  await userEvent.keyboard('{ArrowRight}')
  expect(first).toHaveAttribute('aria-expanded', 'true')
})

test('a large list renders in chunks', async () => {
  const big = Array.from({ length: 3000 }, (_, i) => ({ title: `T${i}`, page: 0, children: [] }))
  render(<Outline items={big} onNavigate={() => {}} />)
  expect(screen.getAllByRole('treeitem').length).toBeLessThan(3000)
  await userEvent.click(screen.getByRole('button', { name: /Show more/ }))
  expect(screen.getAllByRole('treeitem').length).toBeGreaterThan(500)
})
