import { useState } from 'react'

export type EditorMode = 'editing' | 'viewing'

/**
 * The window's mode. Every opened PDF starts in Viewing, which turns every tool that changes the
 * document off; switching to Editing turns text editing on.
 */
export function useEditorMode(initial: EditorMode = 'viewing') {
  return useState<EditorMode>(initial)
}
