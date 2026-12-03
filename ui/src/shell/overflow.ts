export const TOOLBAR_GAP_PX = 8
export const OVERFLOW_BUTTON_PX = 32

export function collapseGroups(widths: readonly number[], available: number): boolean[] {
  const collapsed = widths.map(() => false)
  if (widths.length === 0 || !Number.isFinite(available)) return collapsed

  let used = widths.reduce((sum, width) => sum + width, 0) + TOOLBAR_GAP_PX * (widths.length - 1)
  if (used <= available) return collapsed

  used += OVERFLOW_BUTTON_PX + TOOLBAR_GAP_PX
  for (let i = widths.length - 1; i >= 0 && used > available; i--) {
    collapsed[i] = true
    used -= widths[i] + TOOLBAR_GAP_PX
  }
  return collapsed
}
