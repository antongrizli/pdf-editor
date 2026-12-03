// @vitest-environment node
import { existsSync, readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { expect, test } from 'vitest'
import { fontStack, TWIN_FAMILIES } from './fontStack'

test('a font with a bundled metric twin lists the twin before the generic fallback', () => {
  expect(fontStack('Calibri')).toBe('"Calibri", "Carlito", "Noto Sans", sans-serif')
  expect(fontStack('Cambria')).toBe('"Cambria", "Caladea", "Noto Serif", serif')
  expect(fontStack('Arial')).toBe('"Arial", "Liberation Sans", "Noto Sans", sans-serif')
  expect(fontStack('Helvetica')).toBe('"Helvetica", "Liberation Sans", "Noto Sans", sans-serif')
  expect(fontStack('Times New Roman')).toBe('"Times New Roman", "Liberation Serif", "Noto Serif", serif')
  expect(fontStack('Courier New')).toBe('"Courier New", "Liberation Mono", "Noto Sans Mono", monospace')
  expect(fontStack('Segoe UI')).toBe('"Segoe UI", "Selawik", "Noto Sans", sans-serif')
})

test('names are matched ignoring case, spaces and punctuation', () => {
  expect(fontStack('calibri')).toContain('"Carlito"')
  expect(fontStack('TimesNewRoman')).toContain('"Liberation Serif"')
  expect(fontStack('Segoe-UI')).toContain('"Selawik"')
})

test('the twin itself and fonts without a twin keep the old stack', () => {
  expect(fontStack('Carlito')).toBe('"Carlito", "Noto Sans", sans-serif')
  expect(fontStack('Zapfino')).toBe('"Zapfino", "Noto Sans", sans-serif')
  expect(fontStack('Noto Sans')).toBe('"Noto Sans", sans-serif')
  expect(fontStack('')).toBe('"Noto Sans", sans-serif')
})

test('the stylesheet declares every bundled family and each font file exists', () => {
  const css = readFileSync(new URL('./fonts.css', import.meta.url), 'utf8')
  const families = new Set(Array.from(css.matchAll(/font-family:\s*'([^']+)'/g), ([, name]) => name))
  for (const family of ['Noto Sans', 'Noto Serif', 'Noto Sans Mono', ...new Set(Object.values(TWIN_FAMILIES))]) {
    expect(families, family).toContain(family)
  }
  const files = Array.from(css.matchAll(/url\('([^']+\.ttf)'\)/g), ([, path]) => path)
  expect(files.length).toBeGreaterThanOrEqual(30)
  for (const file of files) {
    expect(existsSync(fileURLToPath(new URL(file, import.meta.url))), file).toBe(true)
  }
})
