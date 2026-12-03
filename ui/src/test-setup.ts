import '@testing-library/jest-dom/vitest'

if (typeof Range !== 'undefined') {
  if (!Range.prototype.getClientRects) Range.prototype.getClientRects = () => Object.assign([], { item: () => null })
  if (!Range.prototype.getBoundingClientRect) Range.prototype.getBoundingClientRect = () => new DOMRect()
}
if (typeof document !== 'undefined' && !document.elementFromPoint) document.elementFromPoint = () => null
