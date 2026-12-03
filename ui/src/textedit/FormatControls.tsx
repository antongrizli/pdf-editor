import { useState } from 'react'
import { useEditorState } from '@tiptap/react'
import type { Editor } from '@tiptap/core'
import { firstFamily, fontStack } from './fontStack'

type FormatSection = 'type' | 'emphasis' | 'paragraph'

interface Props {
  editor: Editor | null
  families: string[]
  compact?: boolean
  section?: FormatSection
}

const ALIGNMENTS = ['left', 'center', 'right', 'justify'] as const

function formatting(editor: Editor) {
  const attributes = editor.getAttributes('textStyle')
  const families = new Set<string>()
  editor.state.doc.descendants((node) => {
    for (const mark of node.marks) {
      if (mark.type.name !== 'textStyle') continue
      const family = firstFamily(mark.attrs.fontFamily)
      if (family) families.add(family)
    }
  })
  const color: unknown = attributes.color
  const size: unknown = attributes.fontSize
  return {
    heading: editor.getAttributes('heading').level as 1 | 2 | 3 | undefined,
    family: firstFamily(attributes.fontFamily),
    families: Array.from(families),
    size: typeof size === 'string' ? size.replace(/pt$/i, '') : '',
    color: typeof color === 'string' && /^#[\da-f]{6}$/i.test(color) ? color : '#000000',
    bold: editor.isActive('bold'),
    italic: editor.isActive('italic'),
    underline: editor.isActive('underline'),
    alignment: ALIGNMENTS.find((textAlign) => editor.isActive({ textAlign })) ?? 'left',
    bulletList: editor.isActive('bulletList'),
    orderedList: editor.isActive('orderedList'),
  }
}

export function FormatControls({ editor, families, compact = false, section }: Props) {
  const state = useEditorState({ editor, selector: ({ editor }) => editor && formatting(editor) })
  const [sizeDraft, setSizeDraft] = useState<{ editor: Editor | null; value: string }>()
  const fontOptions = Array.from(new Set([
    ...families,
    ...(state?.families ?? []),
    ...(state?.family ? [state.family] : []),
  ]))
  const disabled = editor === null
  const isSection = (group: FormatSection) => !section || section === group
  const chain = () => editor?.chain().focus(undefined, { scrollIntoView: false })

  return (
    <div className={'text-format-controls' + (compact ? ' text-format-compact' : '')}>
      {isSection('type') && (
        <div className="text-format-group" role="group" aria-label="Font and style">
          <select
            className="text-format-select"
            aria-label="Paragraph style"
            disabled={disabled}
            value={state?.heading ?? 'normal'}
            onChange={({ currentTarget: { value } }) => {
              if (value === 'normal') chain()?.setParagraph().run()
              else chain()?.toggleHeading({ level: Number(value) as 1 | 2 | 3 }).run()
            }}
          >
            <option value="normal">Normal</option>
            <option value="1">Heading 1</option>
            <option value="2">Heading 2</option>
            <option value="3">Heading 3</option>
          </select>
          <select
            className="text-format-select text-format-family"
            aria-label="Font family"
            disabled={disabled}
            value={state?.family ?? ''}
            onChange={({ currentTarget: { value } }) => chain()?.setFontFamily(fontStack(value)).run()}
          >
            <option value="" disabled>Font family</option>
            {fontOptions.map((family) => <option value={family} key={family}>{family}</option>)}
          </select>
          <input
            className="text-format-size"
            type="number"
            aria-label="Font size"
            title="Font size in points"
            min={1}
            max={500}
            step={0.5}
            disabled={disabled}
            placeholder="pt"
            value={sizeDraft?.editor === editor ? sizeDraft.value : state?.size ?? ''}
            onBlur={() => setSizeDraft(undefined)}
            onChange={({ currentTarget: { value, valueAsNumber } }) => {
              setSizeDraft({ editor, value })
              if (valueAsNumber >= 1 && valueAsNumber <= 500) {
                editor?.chain().setFontSize(valueAsNumber + 'pt').run()
              }
            }}
          />
        </div>
      )}
      {isSection('emphasis') && (
        <div className="text-format-group" role="group" aria-label="Character formatting">
          {([
            ['Bold', 'B', state?.bold, () => chain()?.toggleBold().run()],
            ['Italic', 'I', state?.italic, () => chain()?.toggleItalic().run()],
            ['Underline', 'U', state?.underline, () => chain()?.toggleUnderline().run()],
          ] as const).map(([label, glyph, pressed, run]) => (
            <button
              className="shell-btn text-format-button"
              type="button"
              key={label}
              aria-label={label}
              title={label}
              aria-pressed={pressed ?? false}
              disabled={disabled}
              onMouseDown={(event) => event.preventDefault()}
              onClick={run}
            >
              <span aria-hidden="true">{glyph}</span>
            </button>
          ))}
          <input
            className="text-format-color"
            type="color"
            aria-label="Text color"
            title="Text color"
            disabled={disabled}
            value={state?.color ?? '#000000'}
            onChange={({ currentTarget: { value } }) => editor?.chain().setColor(value).run()}
          />
        </div>
      )}
      {isSection('paragraph') && (
        <div className="text-format-group" role="group" aria-label="Paragraph formatting">
          {ALIGNMENTS.map((alignment) => {
            const label = alignment === 'justify' ? 'Justify' : 'Align ' + alignment
            return (
              <button
                className="shell-btn text-format-button"
                type="button"
                key={alignment}
                aria-label={label}
                title={label}
                aria-pressed={state?.alignment === alignment}
                disabled={disabled}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => chain()?.setTextAlign(alignment).run()}
              >
                <span className="text-format-align" data-align={alignment} aria-hidden="true">
                  <span className="text-format-align-line" />
                  <span className="text-format-align-line" />
                  <span className="text-format-align-line" />
                </span>
              </button>
            )
          })}
          {([
            ['Bulleted list', '•', state?.bulletList, () => chain()?.toggleBulletList().run()],
            ['Numbered list', '1.', state?.orderedList, () => chain()?.toggleOrderedList().run()],
          ] as const).map(([label, glyph, pressed, run]) => (
            <button
              className="shell-btn text-format-button"
              type="button"
              key={label}
              aria-label={label}
              title={label}
              aria-pressed={pressed ?? false}
              disabled={disabled}
              onMouseDown={(event) => event.preventDefault()}
              onClick={run}
            >
              <span aria-hidden="true">{glyph}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  )
}
