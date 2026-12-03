// @vitest-environment node
import { readFileSync } from 'node:fs'
import { expect, test } from 'vitest'

const css = readFileSync(new URL('./styles.css', import.meta.url), 'utf8')

const tokens = (block: string) =>
  Object.fromEntries(Array.from(block.matchAll(/--([\w-]+): (#[\da-f]+);/g), ([, name, value]) => [name, value]))

const [light, dark] = Array.from(css.matchAll(/:root\s*\{([^}]+)\}/g), ([, block]) => tokens(block))

function luminance(hex: string) {
  const [r, g, b] = [1, 3, 5].map((offset) => {
    const channel = parseInt(hex.slice(offset, offset + 2), 16) / 255
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4
  })
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}

function contrast(a: string, b: string) {
  const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x)
  return (high + 0.05) / (low + 0.05)
}

test.each([['light', light], ['dark', dark]] as const)('%s theme meets contrast targets', (_, theme) => {
  expect(Object.keys(theme).sort()).toEqual(
    'bg bg-chrome fg fg-muted border hover accent accent-fg selected dirty banner-bg banner-fg canvas'.split(' ').sort(),
  )
  for (const [fg, bg] of [
    ['fg', 'bg'], ['fg', 'bg-chrome'], ['fg-muted', 'bg'], ['fg-muted', 'bg-chrome'],
    ['banner-fg', 'banner-bg'], ['accent-fg', 'accent'],
  ]) {
    expect(contrast(theme[fg], theme[bg]), `${fg} on ${bg}`).toBeGreaterThanOrEqual(4.5)
  }
  for (const [fg, bg] of [['accent', 'bg'], ['accent', 'bg-chrome'], ['dirty', 'bg-chrome']]) {
    expect(contrast(theme[fg], theme[bg]), `${fg} on ${bg}`).toBeGreaterThanOrEqual(3)
  }
})
