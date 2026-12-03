import { Extension } from '@tiptap/core'
import type { Extensions } from '@tiptap/core'
import { TextAlign } from '@tiptap/extension-text-align'
import { Color, FontFamily, FontSize, TextStyle } from '@tiptap/extension-text-style'
import { StarterKit } from '@tiptap/starter-kit'

/** The core lays out an outermost list and three nested levels. */
const MAX_LIST_LEVELS = 4

/** Tab nests a list item one level and Shift-Tab lifts it; elsewhere Tab moves focus. */
const NestedLists = Extension.create({
  name: 'nestedLists',
  priority: 1000,
  addKeyboardShortcuts() {
    const inList = () => this.editor.isActive('listItem')
    const levels = () => {
      const { $from } = this.editor.state.selection
      let count = 0
      for (let depth = $from.depth; depth > 0; depth -= 1) {
        const name = $from.node(depth).type.name
        if (name === 'bulletList' || name === 'orderedList') count += 1
      }
      return count
    }
    return {
      Tab: () => {
        if (!inList()) return false
        if (levels() < MAX_LIST_LEVELS) this.editor.commands.sinkListItem('listItem')
        return true
      },
      'Shift-Tab': () => {
        if (!inList()) return false
        this.editor.commands.liftListItem('listItem')
        return true
      },
    }
  },
})

export function editorExtensions(): Extensions {
  return [
    StarterKit.configure({
      heading: { levels: [1, 2, 3] },
      blockquote: false,
      codeBlock: false,
      code: false,
      strike: false,
      horizontalRule: false,
      link: false,
      // The core would lay out the appended empty paragraph as an extra line.
      trailingNode: false,
    }),
    TextStyle,
    Color,
    FontFamily,
    FontSize,
    TextAlign.configure({ types: ['heading', 'paragraph'], defaultAlignment: 'left' }),
    NestedLists,
  ]
}
