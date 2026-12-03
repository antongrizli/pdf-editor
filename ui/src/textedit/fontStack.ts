const MONO_NAMES = ['mono', 'courier', 'consolas', 'menlo']
const SERIF_NAMES = ['serif', 'times', 'roman', 'georgia', 'garamond', 'cambria', 'book', 'minion']

export function firstFamily(stack: unknown): string {
  if (typeof stack !== 'string') return ''
  const family = stack.trim()
  const first = /^(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|([^,]+))/.exec(family)
  if (!first) return ''
  return (first[1] ?? first[2] ?? first[3]).replace(/\\(.)/g, '$1').trim()
}

/**
 * Bundled open fonts that draw with the letter widths of popular fonts that may be missing:
 * the editor previews, and the core writes, text in the twin, so both wrap the same way. Keys are
 * lower case without spaces or punctuation. Mirrors `fonts::bundled_twin` in the Rust core.
 */
export const TWIN_FAMILIES: Record<string, string> = {
  calibri: 'Carlito',
  cambria: 'Caladea',
  arial: 'Liberation Sans',
  arialmt: 'Liberation Sans',
  helvetica: 'Liberation Sans',
  timesnewroman: 'Liberation Serif',
  timesnewromanps: 'Liberation Serif',
  timesnewromanpsmt: 'Liberation Serif',
  times: 'Liberation Serif',
  couriernew: 'Liberation Mono',
  couriernewps: 'Liberation Mono',
  couriernewpsmt: 'Liberation Mono',
  courier: 'Liberation Mono',
  segoeui: 'Selawik',
}

const twinOf = (family: string): string | undefined =>
  TWIN_FAMILIES[family.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '')]

export function fontStack(family: string): string {
  const name = family.toLowerCase()
  let fallback = 'Noto Sans'
  let generic = 'sans-serif'
  if (MONO_NAMES.some((part) => name.includes(part))) {
    fallback = 'Noto Sans Mono'
    generic = 'monospace'
  } else if (!name.includes('sans serif') && SERIF_NAMES.some((part) => name.includes(part))) {
    fallback = 'Noto Serif'
    generic = 'serif'
  }
  const safe = family.replace(/\p{Cc}/gu, '').replace(/\\/g, '\\\\').replace(/"/g, '\\"')
  if (!safe || name === fallback.toLowerCase()) return '"' + fallback + '", ' + generic
  const twin = twinOf(family)
  return twin && twin.toLowerCase() !== name
    ? '"' + safe + '", "' + twin + '", "' + fallback + '", ' + generic
    : '"' + safe + '", "' + fallback + '", ' + generic
}
