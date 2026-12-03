/** Pure selection and drop-target logic for the thumbnail strip (0-based page indices). */

export interface ClickMods {
  meta: boolean
  shift: boolean
}

const range = (a: number, b: number) => {
  const [lo, hi] = a <= b ? [a, b] : [b, a]
  return Array.from({ length: hi - lo + 1 }, (_, i) => lo + i)
}

/**
 * The selection after clicking `clicked`. Plain click: only that page. ⌘-click: toggle it.
 * Shift-click: the anchor..clicked range, replacing the selection (anchor kept; a plain click
 * when there is no anchor). `selected` is always sorted ascending and unique.
 */
export function nextSelection(
  prev: number[],
  clicked: number,
  mods: ClickMods,
  anchor: number | null,
): { selected: number[]; anchor: number } {
  if (mods.shift && anchor !== null) return { selected: range(anchor, clicked), anchor }
  if (mods.meta && !mods.shift) {
    const selected = prev.includes(clicked)
      ? prev.filter((p) => p !== clicked)
      : [...prev, clicked].sort((a, b) => a - b)
    return { selected, anchor: clicked }
  }
  return { selected: [clicked], anchor: clicked }
}

/** The insertion index in the strip at the hit element, or null outside the strip. */
export function thumbDropIndex(el: Element | null, clientY: number): number | null {
  const strip = el?.closest('nav.thumbnails[data-count]')
  if (!strip) return null
  const thumb = el?.closest('[data-page]')
  if (!thumb || !strip.contains(thumb)) return Number(strip.getAttribute('data-count'))

  const { top, height } = thumb.getBoundingClientRect()
  const page = Number(thumb.getAttribute('data-page'))
  return clientY > top + height / 2 ? page + 1 : page
}

/**
 * The core's `to` (index of the first moved page in the result) for dropping `selected` before
 * the page currently at `beforeIndex` (`beforeIndex == count` means at the end).
 */
export function moveDestination(selected: number[], beforeIndex: number): number {
  return beforeIndex - selected.filter((p) => p < beforeIndex).length
}

/** True when moving `selected` to `to` would leave the document unchanged. */
export function isNoopMove(selected: number[], to: number): boolean {
  return selected.every((p, i) => p === to + i)
}
