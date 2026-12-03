export type Shortcut = 'new' | 'open' | 'save' | 'saveAs' | 'find' | 'undo' | 'redo' | 'toggleSidebar' | 'print'

/**
 * Maps a keydown to an app shortcut. While focus is in an editable field, ⌘Z / ⇧⌘Z are left
 * to the field's native undo (null), so typing in the search box never edits the document.
 * Key auto-repeat (`e.repeat`) is ignored for undo/redo.
 */
export function matchShortcut(
  e: Pick<KeyboardEvent, 'key' | 'metaKey' | 'shiftKey'> & { repeat?: boolean; ctrlKey?: boolean },
  inEditable: boolean,
): Shortcut | null {
  if (!e.metaKey) return null
  const key = e.key.toLowerCase()
  if (e.ctrlKey) return key === 's' && !e.shiftKey && !e.repeat ? 'toggleSidebar' : null
  switch (key) {
    case 'n':
      return e.shiftKey ? null : 'new'
    case 'o':
      return 'open'
    case 's':
      return e.shiftKey ? 'saveAs' : 'save'
    case 'p':
      return e.shiftKey ? null : 'print'
    case 'f':
      return 'find'
    case 'z':
      if (inEditable || e.repeat) return null // held ⌘Z must not fire a burst of undos
      return e.shiftKey ? 'redo' : 'undo'
    default:
      return null
  }
}

/** True for input, textarea, select and anything inside a [contenteditable] region. */
export function isEditableTarget(t: EventTarget | null): boolean {
  if (!(t instanceof Element)) return false
  return t.matches('input, textarea, select') || t.closest('[contenteditable]:not([contenteditable="false"])') !== null
}
