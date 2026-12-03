import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, test, vi } from 'vitest'
import { describeError } from '../errors'
import SearchBar from './SearchBar'

test('enter submits, shows count, arrows step', async () => {
  const onSearch = vi.fn()
  const onStep = vi.fn()
  render(<SearchBar onSearch={onSearch} hitCount={3} active={0} onStep={onStep} />)
  await userEvent.type(screen.getByRole('searchbox'), 'alpha{Enter}')
  expect(onSearch).toHaveBeenCalledWith('alpha')
  expect(screen.getByText('1 / 3')).toBeInTheDocument()
  await userEvent.click(screen.getByRole('button', { name: 'Next match' }))
  expect(onStep).toHaveBeenCalledWith(1)
  await userEvent.click(screen.getByRole('button', { name: 'Previous match' }))
  expect(onStep).toHaveBeenCalledWith(-1)
})

test('describeError gives human messages', () => {
  expect(describeError({ kind: 'InvalidPdf', message: 'x' })).toBe('This file is not a valid PDF or is damaged.')
  expect(describeError({ kind: 'WrongPassword' })).toBe('Incorrect password.')
})
