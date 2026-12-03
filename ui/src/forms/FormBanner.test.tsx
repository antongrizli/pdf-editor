import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import FormBanner from './FormBanner'

afterEach(cleanup)

test('a form shows its field count and a Fill form button', async () => {
  const onFill = vi.fn()
  render(<FormBanner info={{ fields: 3, widgets: 4, xfa: false, hasSignatureFields: false }} filling={false} onFill={onFill} />)
  expect(screen.getByText(/This form has 3 fields/)).toBeInTheDocument()
  await userEvent.click(screen.getByRole('button', { name: 'Fill form' }))
  expect(onFill).toHaveBeenCalledTimes(1)
  expect(screen.queryByText(/not recalculated/i)).toBeNull()
})

test('one field reads in the singular and an XFA form says values are not recalculated', () => {
  render(<FormBanner info={{ fields: 1, widgets: 1, xfa: true, hasSignatureFields: false }} filling={false} onFill={vi.fn()} />)
  expect(screen.getByText(/This form has 1 field\./)).toBeInTheDocument()
  expect(screen.getByText(/not recalculated/i)).toBeInTheDocument()
})

test('nothing shows without a form, and while filling only the XFA note remains', () => {
  const { container, rerender } = render(<FormBanner info={{ fields: 0, widgets: 0, xfa: false, hasSignatureFields: false }} filling={false} onFill={vi.fn()} />)
  expect(container).toBeEmptyDOMElement()
  rerender(<FormBanner info={{ fields: 2, widgets: 2, xfa: false, hasSignatureFields: false }} filling onFill={vi.fn()} />)
  expect(container).toBeEmptyDOMElement()
  rerender(<FormBanner info={{ fields: 2, widgets: 2, xfa: true, hasSignatureFields: false }} filling onFill={vi.fn()} />)
  expect(screen.getByText(/not recalculated/i)).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Fill form' })).toBeNull()
})
