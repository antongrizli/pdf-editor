import { expect, test } from 'vitest'
import { compressedName, formatSize, maxBytes, savedPercent } from './size'

test('formatSize rounds up', () => {
  expect(formatSize(1048577)).toBe('1.1 MB')
  expect(formatSize(5 * 1048576)).toBe('5.0 MB')
  expect(formatSize(1500)).toBe('2 KB')
  expect(formatSize(0)).toBe('0 KB')
})

test('maxBytes uses binary megabytes', () => {
  expect(maxBytes(5)).toBe(5242880)
  expect(maxBytes(0.1)).toBe(104857)
})

test('savedPercent floors and never goes negative', () => {
  expect(savedPercent(1000, 333)).toBe(66)
  expect(savedPercent(100, 120)).toBe(0)
  expect(savedPercent(0, 0)).toBe(0)
})

test('compressedName keeps the parent directory and replaces the PDF extension', () => {
  expect(compressedName('/a/b/Form.pdf', 'Form.pdf')).toBe('/a/b/Form (compressed).pdf')
  expect(compressedName('/a/b/Form.PDF', 'Form.PDF')).toBe('/a/b/Form (compressed).pdf')
  expect(compressedName(null, 'Untitled')).toBe('Untitled (compressed).pdf')
})
