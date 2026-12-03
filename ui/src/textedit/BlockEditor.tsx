import { useEffect, useRef } from 'react'
import { EditorContent, useEditor } from '@tiptap/react'
import { Extension } from '@tiptap/core'
import type { Editor, JSONContent } from '@tiptap/core'
import type { RectPt, TextBlock } from '../api/types'
import { PT_TO_CSS } from '../viewer/layout'
import { blockToDoc } from './blockDoc'
import { editorExtensions } from './extensions'
import './fonts.css'

interface Props {
  block: TextBlock
  scale: number
  /** Where the area is being dragged to; defaults to the block's own rect. */
  frame?: RectPt
  submitting?: boolean
  commitOnOutsideClick?: boolean
  onReady(editor: Editor): void
  onCommit(content: JSONContent): void
  onCancel(): void
  onChange?(content: JSONContent): void
}

const COMMIT_EVENT = 'pdf-editor-block-commit'
const CANCEL_EVENT = 'pdf-editor-block-cancel'

/**
 * Mod-Enter commits and Escape cancels. These run as a keymap ahead of StarterKit's, which
 * binds Mod-Enter to a hard break: a bubbling DOM handler would commit that extra break too.
 * The keymap only signals the wrapper, which holds the current callbacks.
 */
const BlockKeys = Extension.create({
  name: 'blockKeys',
  priority: 10000,
  addKeyboardShortcuts() {
    const signal = (type: string) => ({ editor }: { editor: Editor }) => {
      if (editor.view.composing) return false // an IME composition handles its own keys
      editor.view.dom.dispatchEvent(new Event(type, { bubbles: true }))
      return true
    }
    return { 'Mod-Enter': signal(COMMIT_EVENT), Escape: signal(CANCEL_EVENT) }
  },
})

export default function BlockEditor({ block, scale, frame, submitting = false, commitOnOutsideClick = true, onReady, onCommit, onCancel, onChange }: Props) {
  const wrapper = useRef<HTMLDivElement>(null)
  const editor = useEditor({
    content: blockToDoc(block),
    extensions: [...editorExtensions(), BlockKeys],
    autofocus: 'end',
    editorProps: {
      attributes: { role: 'textbox', 'aria-label': 'Edit PDF text', 'aria-multiline': 'true' },
    },
    onUpdate: ({ editor }) => onChange?.(editor.getJSON()),
  })

  useEffect(() => {
    if (editor) onReady(editor)
  }, [editor, onReady])
  useEffect(() => {
    editor?.setEditable(!submitting, false)
  }, [editor, submitting])

  useEffect(() => {
    const root = wrapper.current
    if (!editor || !root) return
    const commit = () => { if (!submitting) onCommit(editor.getJSON()) }
    const cancel = () => { if (!submitting) onCancel() }
    root.addEventListener(COMMIT_EVENT, commit)
    root.addEventListener(CANCEL_EVENT, cancel)
    return () => {
      root.removeEventListener(COMMIT_EVENT, commit)
      root.removeEventListener(CANCEL_EVENT, cancel)
    }
  }, [editor, onCommit, onCancel, submitting])

  useEffect(() => {
    if (!editor || !commitOnOutsideClick) return
    function handlePointerDown(event: PointerEvent) {
      if (!(event.target instanceof Element) || wrapper.current?.contains(event.target)
        || event.target.closest('[data-text-toolbar]') || event.button > 0) return
      if (!submitting && editor) onCommit(editor.getJSON())
    }
    document.addEventListener('pointerdown', handlePointerDown)
    return () => document.removeEventListener('pointerdown', handlePointerDown)
  }, [commitOnOutsideClick, editor, onCommit, submitting])

  const { x, y, w, h } = frame ?? block.rect
  const firstStyle = block.content.paragraphs.find((paragraph) => paragraph.runs.length > 0)?.runs[0].style
  return (
    <div
      className="block-editor"
      ref={wrapper}
      style={{
        left: x * scale, top: y * scale, width: `${w}pt`, minHeight: `${h}pt`,
        transform: `scale(${scale / PT_TO_CSS})`,
        fontFamily: firstStyle?.cssFamily,
        fontSize: firstStyle ? `${firstStyle.sizePt}pt` : undefined,
        lineHeight: firstStyle ? block.lineHeightPt / firstStyle.sizePt : 1.2,
        color: firstStyle?.color,
      }}
    >
      <EditorContent editor={editor} />
    </div>
  )
}
