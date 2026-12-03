import { useId, useState } from 'react'
import ShellToolbar from '../shell/ShellToolbar'
import type { ToolbarAction } from '../shell/ShellToolbar'
import { MB_MAX, MB_MIN, MB_PRESETS, PERCENT_MAX, PERCENT_MIN } from './size'
import type { useCompress } from './useCompress'

type State = ReturnType<typeof useCompress>

export function CompressToolbar({ state, canSave, onSave }: {
  state: State
  canSave: boolean
  onSave(): void
}) {
  const [custom, setCustom] = useState(false)
  const { result, running, stale, cancel } = state
  const saveEnabled = canSave && result !== null && !stale && !running && result.report.bytesAfter < result.report.bytesBefore
  const actions: ToolbarAction[] = [{
    id: 'save-compressed-copy', label: 'Save compressed copy…', icon: 'file-down', onClick: onSave, disabled: !saveEnabled,
  }]
  if (running) actions.push({ id: 'cancel-compress', label: 'Cancel', icon: 'x', onClick: cancel })

  return <ShellToolbar label="Compress" groups={[
    { id: 'mode', label: 'Mode', actions: [], controls: <ModeControls state={state} custom={custom} setCustom={setCustom} /> },
    { id: 'save', label: 'Save', actions },
  ]} />
}

function ModeControls({ state, custom, setCustom }: {
  state: State
  custom: boolean
  setCustom(value: boolean): void
}) {
  const radioName = useId()
  const { mode, setMode, percent, setPercent, mb, setMb } = state
  const preset = !custom && MB_PRESETS.some((value) => value === mb) ? String(mb) : 'custom'

  return (
    <div className="compress-mode-controls" role="radiogroup" aria-label="Compression target">
      <div className="compress-mode-choice">
        <label><input type="radio" name={radioName} checked={mode === 'percent'} onChange={() => setMode('percent')} /> Reduce by</label>
        <input type="number" aria-label="Reduction percentage" min={PERCENT_MIN} max={PERCENT_MAX}
          value={Number.isNaN(percent) ? '' : percent} disabled={mode !== 'percent'}
          onChange={(event) => setPercent(event.currentTarget.valueAsNumber)} />
        <span>%</span>
      </div>
      <div className="compress-mode-choice">
        <label><input type="radio" name={radioName} checked={mode === 'maxSize'} onChange={() => setMode('maxSize')} /> No bigger than</label>
        <select aria-label="Maximum size" value={preset} disabled={mode !== 'maxSize'} onChange={(event) => {
          const value = event.currentTarget.value
          setCustom(value === 'custom')
          if (value !== 'custom') setMb(Number(value))
        }}>
          {MB_PRESETS.map((value) => <option key={value} value={value}>{value} MB</option>)}
          <option value="custom">Custom…</option>
        </select>
        {mode === 'maxSize' && preset === 'custom' && <>
          <input type="number" aria-label="Custom maximum size (MB)" min={MB_MIN} max={MB_MAX} step="any"
            value={Number.isNaN(mb) ? '' : mb} onChange={(event) => setMb(event.currentTarget.valueAsNumber)} />
          <span>MB</span>
        </>}
      </div>
    </div>
  )
}
