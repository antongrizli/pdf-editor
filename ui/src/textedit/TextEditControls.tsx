import type { ComponentProps } from 'react'
import { FormatControls } from './FormatControls'

type Props = Pick<ComponentProps<typeof FormatControls>, 'editor' | 'families' | 'section'>

export function TextEditControls({ editor, families, section }: Props) {
  return (
    <div className="text-edit-controls" data-text-toolbar="">
      <FormatControls editor={editor} families={families} section={section} />
    </div>
  )
}
