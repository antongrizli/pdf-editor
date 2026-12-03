import type { ReactNode } from 'react'
import Icon from './icons'
import { stepZoom } from './zoom'
import type { EditorMode } from './mode'

interface Props {
  fileName?: string
  dirty: boolean
  hasDoc: boolean
  canUndo: boolean
  canRedo: boolean
  onUndo(): void
  onRedo(): void
  zoom: number
  onZoom(zoom: number): void
  onFitWidth(): void
  sidebarCollapsed: boolean
  onToggleSidebar(): void
  search: ReactNode
  mode?: EditorMode
  onMode?(mode: EditorMode): void
  /** An open text edit: Viewing waits for it, so typed text is never thrown away. */
  modeLocked?: boolean
}

export default function TitleStrip({
  fileName, dirty, hasDoc, canUndo, canRedo, onUndo, onRedo, zoom, onZoom,
  onFitWidth, sidebarCollapsed, onToggleSidebar, search, mode = 'editing', onMode, modeLocked = false,
}: Props) {
  const sidebarLabel = sidebarCollapsed ? 'Show sidebar' : 'Hide sidebar'

  return (
    <header data-text-toolbar className="titlestrip">
      <button
        className="icon-btn"
        type="button"
        aria-label={sidebarLabel}
        aria-controls={hasDoc ? 'sidebar' : undefined}
        aria-expanded={!sidebarCollapsed}
        title={`${sidebarLabel} (⌃⌘S)`}
        disabled={!hasDoc}
        onClick={onToggleSidebar}
      >
        <Icon name="panel-left" />
      </button>
      <div className="titlestrip-document">
        {fileName !== undefined && <span className="titlestrip-name" title={fileName}>{fileName}</span>}
        {fileName !== undefined && dirty && <span className="dirty-dot" role="img" aria-label="Unsaved changes">●</span>}
      </div>
      <button className="icon-btn" type="button" aria-label="Undo" title="Undo (⌘Z)" disabled={!canUndo} onClick={onUndo}>
        <Icon name="undo-2" />
      </button>
      <button className="icon-btn" type="button" aria-label="Redo" title="Redo (⇧⌘Z)" disabled={!canRedo} onClick={onRedo}>
        <Icon name="redo-2" />
      </button>
      <button className="icon-btn" type="button" aria-label="Zoom out" title="Zoom out" disabled={!hasDoc} onClick={() => onZoom(stepZoom(zoom, -1))}>
        <Icon name="zoom-out" />
      </button>
      <span className="titlestrip-zoom" aria-label="Zoom level">{Math.round(zoom * 100)}%</span>
      <button className="icon-btn" type="button" aria-label="Zoom in" title="Zoom in" disabled={!hasDoc} onClick={() => onZoom(stepZoom(zoom, 1))}>
        <Icon name="zoom-in" />
      </button>
      <button className="icon-btn" type="button" aria-label="Fit Width" title="Fit Width" disabled={!hasDoc} onClick={onFitWidth}>
        <Icon name="move-horizontal" />
      </button>
      {onMode && (
        <div className="mode-switch" role="radiogroup" aria-label="Mode">
          {(['editing', 'viewing'] as const).map((value) => (
            <label key={value} className={mode === value ? 'mode-switch-on' : undefined}>
              <input
                type="radio"
                name="editor-mode"
                value={value}
                checked={mode === value}
                disabled={!hasDoc || (modeLocked && value === 'viewing')}
                title={modeLocked && value === 'viewing' ? 'Finish or cancel the open text edit first' : undefined}
                onChange={() => onMode(value)}
              />
              <span>{value === 'editing' ? 'Editing' : 'Viewing'}</span>
            </label>
          ))}
        </div>
      )}
      {search}
    </header>
  )
}
