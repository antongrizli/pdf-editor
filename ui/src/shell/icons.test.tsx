import { cleanup, render } from '@testing-library/react'
import { afterEach, expect, test } from 'vitest'
import Icon, { ICON_NAMES } from './icons'

afterEach(cleanup)

test.each(ICON_NAMES)('%s renders a decorative glyph', (name) => {
  const { container } = render(<Icon name={name} />)
  const svg = container.querySelector('svg')
  expect(svg).toHaveAttribute('aria-hidden', 'true')
  expect(svg).toHaveAttribute('focusable', 'false')
  expect(svg).toHaveAttribute('viewBox', '0 0 24 24')
  expect(svg).toHaveAttribute('width', '16')
  expect(svg).toHaveAttribute('stroke', 'currentColor')
  expect(svg).toHaveAttribute('fill', 'none')
  expect(svg?.childElementCount).toBeGreaterThan(0)
})

test('the icon set includes the document glyph and supports custom sizes', () => {
  expect(new Set(ICON_NAMES).has("file")).toBe(true)
  const { container } = render(<Icon name="save" size={20} />)
  const svg = container.querySelector('svg')
  expect(svg).toHaveAttribute('width', '20')
  expect(svg).toHaveAttribute('height', '20')
})
