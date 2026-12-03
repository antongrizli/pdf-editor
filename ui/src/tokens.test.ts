// @vitest-environment node
import { readFileSync } from 'node:fs'
import { expect, test } from 'vitest'

const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8')
const tokens = read('./tokens.css')

const [light, dark] = (() => {
  const [first, rest] = tokens.split('@media (prefers-color-scheme: dark)')
  return [first, rest ?? '']
})()
const declared = (block: string) =>
  Object.fromEntries(Array.from(block.matchAll(/--([\w-]+):\s*([^;]+);/g), ([, name, value]) => [name, value.trim()]))

const REQUIRED = [
  'surface', 'surface-raised', 'chrome', 'text', 'text-muted', 'line', 'accent-soft', 'danger', 'warning',
  'paper', 'ink', 'scrim', 'highlight', 'highlight-active', 'highlight-ring', 'overlap-fill',
  'on-paper-accent', 'on-paper-accent-soft', 'on-paper-warning', 'on-paper-danger',
  'radius-sm', 'radius-md', 'radius-lg', 'radius-pill',
  'shadow-1', 'shadow-2',
  'space-1', 'space-2', 'space-3', 'space-4', 'space-5', 'space-6',
  'font-ui', 'font-size-ui',
]

test('every design token is declared on :root', () => {
  const names = Object.keys(declared(light))
  for (const token of REQUIRED) expect(names, token).toContain(token)
})

test('every token with a literal colour is redeclared for dark mode', () => {
  const lightTokens = declared(light)
  const darkTokens = declared(dark)
  // Colours drawn on the white page stay the same in both schemes.
  const onPaper = (name: string) => ['paper', 'ink', 'highlight', 'highlight-active', 'highlight-ring', 'overlap-fill'].includes(name)
    || name.startsWith('on-paper-')
  const literal = Object.entries(lightTokens).filter(([name, value]) => /#[\da-f]{3,8}/i.test(value) && !onPaper(name))
  expect(literal.length).toBeGreaterThan(5)
  for (const [name] of literal) expect(Object.keys(darkTokens), name).toContain(name)
})

test('stylesheets use tokens instead of literal colours', () => {
  // The legacy theme blocks in styles.css hold the contrast-tested palette.
  const styles = read('./styles.css').replace(/:root\s*\{[^}]*\}/g, '').replace(/@media[^{]*\{\s*\}/g, '')
  for (const [name, source] of [
    ['styles.css', styles],
    ['layoutPreview.css', read('./textedit/layoutPreview.css')],
    ['fonts.css', read('./textedit/fonts.css')],
  ] as const) {
    const hex = source.match(/#[\da-f]{3,8}\b/gi) ?? []
    expect(hex, `${name} has literal colours`).toEqual([])
  }
})

const luminance = (hex: string) => {
  const [r, g, b] = [1, 3, 5].map((offset) => {
    const channel = parseInt(hex.slice(offset, offset + 2), 16) / 255
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4
  })
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}
const contrast = (a: string, b: string) => {
  const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x)
  return (high + 0.05) / (low + 0.05)
}

test('marks drawn on the white page keep their colour in dark mode and stay visible on it', () => {
  const lightTokens = declared(light)
  const darkTokens = declared(dark)
  const paper = lightTokens.paper
  for (const name of ['on-paper-accent', 'on-paper-warning', 'on-paper-danger']) {
    expect(Object.keys(darkTokens), `${name} must not change in dark mode`).not.toContain(name)
    expect(contrast(lightTokens[name], paper), name).toBeGreaterThanOrEqual(3)
  }
  for (const name of ['highlight', 'highlight-active', 'highlight-ring', 'overlap-fill']) {
    expect(Object.keys(darkTokens), `${name} is drawn on paper`).not.toContain(name)
  }
})

test('the unsaved-changes colour is legible on the status bar in both schemes', () => {
  const [lightRoot, darkRoot] = Array.from(read('./styles.css').matchAll(/:root\s*\{([^}]+)\}/g), ([, block]) => declared(block))
  for (const [scheme, tokensOfScheme, root] of [['light', declared(light), lightRoot], ['dark', declared(dark), darkRoot]] as const) {
    const warning = tokensOfScheme.warning ?? declared(light).warning
    expect(contrast(warning, root['bg-chrome']), `warning on chrome (${scheme})`).toBeGreaterThanOrEqual(3)
  }
})

test('marks on the page use the on-paper colours, not the interface ones', () => {
  const sources = [read('./styles.css'), read('./textedit/layoutPreview.css')].join('\n')
  const rule = (selector: string) => {
    const match = new RegExp(`${selector.replace(/[.[\]]/g, '\\$&')}\\s*\\{([^}]*)\\}`).exec(sources)
    expect(match, selector).not.toBeNull()
    return match![1]
  }
  for (const selector of ['.text-outline', '.text-outline-complex', '.text-layout-outline', '.area-handles', '.table-outline']) {
    const body = rule(selector)
    expect(body, selector).toMatch(/var\(--on-paper-/)
    expect(body, selector).not.toMatch(/var\(--(accent|warning|danger)\)/)
  }
})
