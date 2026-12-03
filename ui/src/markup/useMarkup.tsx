import { useCallback, useEffect, useState } from 'react'
import type { DocInfo } from '../api/types'
import type { ApplyTextEdit } from '../textedit/useTextEditing'
import MarkupLayer from './MarkupLayer'
import { hasColor, MARKUP_COLORS } from './markupTools'
import type { ColorTool, MarkupTool, Rgb } from './markupTools'

/**
 * Annotation tool state for the Edit tab: one active tool at a time, a colour per markup style,
 * and the per-page overlay. Escape, or leaving the editor, clears the tool.
 */
export function useMarkup(doc: DocInfo | null, enabled: boolean, applyEdit: ApplyTextEdit) {
  // The tool belongs to one document and one enabled state: a different key means no tool.
  const key = `${doc?.id}:${enabled}`
  const [held, setHeld] = useState<{ key: string; tool: MarkupTool }>({ key, tool: null })
  const [selection, setSelection] = useState<{ key: string; page: number; id: number | string; revision: number }>()
  const tool = held.key === key ? held.tool : null
  const selectionKey = `${key}:${tool}`
  const setTool = useCallback(
    (next: MarkupTool | ((current: MarkupTool) => MarkupTool)) => {
      setSelection(undefined)
      setHeld((previous) => {
        const current = previous.key === key ? previous.tool : null
        return { key, tool: typeof next === 'function' ? next(current) : next }
      })
    },
    [key],
  )
  const [chosen, setChosen] = useState<Partial<Record<ColorTool, Rgb>>>({})
  const [shapeWidth, setShapeWidth] = useState(2)
  const [shapeFill, setShapeFill] = useState<Rgb>()
  const active = enabled && doc !== null && tool !== null

  useEffect(() => {
    if (!active) return
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && tool !== 'select') setTool(null)
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [active, tool, setTool])

  const color: Rgb = hasColor(tool) ? (chosen[tool] ?? MARKUP_COLORS[tool]) : MARKUP_COLORS.highlight
  const toggle = useCallback((next: Exclude<MarkupTool, null>) => setTool((current) => (current === next ? null : next)), [setTool])
  const setColor = useCallback((rgb: Rgb) => {
    if (hasColor(tool)) setChosen((previous) => ({ ...previous, [tool]: rgb }))
  }, [tool])

  return {
    tool: enabled ? tool : null,
    toggle,
    color,
    setColor,
    shapeWidth, setShapeWidth, shapeFill, setShapeFill,
    drawing: hasColor(tool),
    active,
    cancel: () => setTool(null),
    clearSelection: () => setSelection(undefined),
    render(page: number, scale: number, showNotes = false, onSelectNote?: () => void) {
      if (!doc || (!active && !showNotes)) return null
      return <MarkupLayer key={`markup:${doc.id}:${page}:${tool}`} doc={doc} page={page} scale={scale} tool={tool} readOnly={!enabled}
        color={color} shapeWidth={shapeWidth} shapeFill={shapeFill} applyEdit={applyEdit} showNotes={showNotes}
        selection={{
          id: selection?.key === selectionKey && selection.page === page &&
            (typeof selection.id !== 'string' || !selection.id.startsWith('foreign:') || selection.revision === doc.revision)
            ? selection.id : undefined,
          onChange: (id) => {
            if (id !== undefined && tool === null) onSelectNote?.()
            setSelection(id === undefined ? undefined : { key: selectionKey, page, id, revision: doc.revision })
          },
        }} />
    },
  }
}
