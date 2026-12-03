import type { Editor } from '@tiptap/core'
import { useState } from 'react'
import { applyPreset, presetFromEditor, stylesStore } from './styles'
import { useStyles } from './useStyles'

let counter = 0
const newId = () => globalThis.crypto?.randomUUID?.() ?? `style-${Date.now()}-${counter++}`

/** Saved text styles: apply one to the open text area, delete it, or save the current look. */
export default function StylePicker({ editor }: { editor: Editor | null }) {
  const { presets, corrupt } = useStyles()
  const [chosen, setChosen] = useState('')
  const [name, setName] = useState('')
  const selected = presets.find((preset) => preset.id === chosen)
  const none = editor === null

  return (
    <div className="style-picker text-format-group" role="group" aria-label="Styles" data-text-toolbar="">
      <select
        className="text-format-select"
        aria-label="Saved styles"
        disabled={none || presets.length === 0}
        value={selected ? chosen : ''}
        onChange={({ currentTarget }) => setChosen(currentTarget.value)}
      >
        <option value="" disabled>Saved styles</option>
        {presets.map((preset) => <option value={preset.id} key={preset.id}>{preset.name}</option>)}
      </select>
      <button
        className="shell-btn text-format-button"
        type="button"
        aria-label="Apply style"
        title="Apply the chosen style to the whole text area"
        disabled={none || !selected}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => { if (editor && selected) applyPreset(editor, selected) }}
      >
        Apply
      </button>
      <button
        className="shell-btn text-format-button"
        type="button"
        aria-label="Delete style"
        title="Delete the chosen style"
        disabled={!selected}
        onClick={() => {
          if (!selected) return
          stylesStore.remove(selected.id)
          setChosen('')
        }}
      >
        Delete
      </button>
      <input
        className="text-format-size style-name"
        aria-label="New style name"
        placeholder="New style"
        maxLength={40}
        disabled={none}
        value={name}
        onChange={({ currentTarget }) => setName(currentTarget.value)}
      />
      <button
        className="shell-btn text-format-button"
        type="button"
        aria-label="Save as style"
        title="Save the current formatting as a style"
        disabled={none || name.trim() === ''}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          if (!editor || name.trim() === '') return
          stylesStore.add(presetFromEditor(editor, name, newId()))
          setName('')
        }}
      >
        Save
      </button>
      {corrupt && <span role="note" className="style-note">Saved styles could not be read and were reset.</span>}
    </div>
  )
}
