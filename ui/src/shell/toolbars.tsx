import type { Editor } from '@tiptap/core'
import { TextEditControls } from '../textedit/TextEditControls'
import StylePicker from '../textedit/StylePicker'
import ShellToolbar from './ShellToolbar'
import type { PageAction } from '../document/pageActions'
import type { IconName } from './icons'
import type { ToolbarGroup } from './ShellToolbar'
import type { MarkupTool, Rgb } from '../markup/markupTools'
import ShapeStyle from '../markup/ShapeStyle'
import { isClosedShape, isShape, PALETTE } from '../markup/markupTools'

const IMAGE_INPUT_ID = 'insert-image-file'

export function fileGroups({ hasDoc, editing = false, onNew, onOpen, onCloseDocument, onSave, onSaveAs, onPrint, onConvert, onCertificate, onSignatures, certificateDisabled }: {
  hasDoc: boolean
  /** A text block is open: its text is not in the document yet, so file commands wait. */
  editing?: boolean
  onNew?(): void
  onOpen(): void
  onCloseDocument?(): void
  onSave(): void
  onSaveAs(): void
  onPrint?(): void
  onConvert?(): void
  onCertificate?(): void
  onSignatures?(): void
  certificateDisabled?: string
}): ToolbarGroup[] {
  const groups: ToolbarGroup[] = [{
    id: 'file',
    label: 'File',
    actions: [
      { id: 'new', label: 'New', icon: 'file', title: 'New (⌘N)', onClick: () => onNew?.(), disabled: editing },
      { id: 'open', label: 'Open', icon: 'folder-open', title: 'Open (⌘O)', onClick: onOpen, disabled: editing },
      ...(onCloseDocument ? [{
        id: 'close-document', label: 'Close document', icon: 'file-x' as const,
        onClick: onCloseDocument, disabled: !hasDoc || editing,
      }] : []),
      { id: 'save', label: 'Save', icon: 'save', title: 'Save (⌘S)', onClick: onSave, disabled: !hasDoc || editing },
      { id: 'saveAs', label: 'Save As', icon: 'file-down', title: 'Save As (⇧⌘S)', onClick: onSaveAs,
        disabled: !hasDoc || editing },
      { id: 'print', label: 'Print', icon: 'printer', title: 'Print (⌘P)', onClick: () => onPrint?.(),
        disabled: !hasDoc || editing },
    ],
  }]
  if (onConvert) groups.push({
    id: 'conversion', label: 'Conversion', actions: [
      { id: 'convert', label: 'Convert document…', icon: 'file-output', onClick: onConvert, disabled: !hasDoc || editing },
    ],
  })
  if (onCertificate && onSignatures) groups.push({
    id: 'certificate', label: 'Certificate signatures', actions: [
      { id: 'certificate-sign', label: 'Sign with certificate…', icon: 'file',
        onClick: onCertificate, disabled: !hasDoc || editing || !!certificateDisabled, title: certificateDisabled },
      { id: 'signature-info', label: 'Signatures', icon: 'file', onClick: onSignatures, disabled: !hasDoc || editing },
    ],
  })
  return groups
}

export function pagesGroups({ hasDoc, onPageAction }: {
  hasDoc: boolean
  onPageAction(action: PageAction): void
}): ToolbarGroup[] {
  const action = (id: PageAction, label: string, icon: IconName) =>
    ({ id, label, icon, onClick: () => onPageAction(id), disabled: !hasDoc })

  return [
    { id: 'rotate', label: 'Rotate', actions: [
      action('rotateLeft', 'Rotate Left', 'rotate-ccw'),
      action('rotateRight', 'Rotate Right', 'rotate-cw'),
    ] },
    { id: 'delete', label: 'Delete', actions: [action('delete', 'Delete', 'trash-2')] },
    { id: 'insert', label: 'Insert', actions: [
      action('insertBlankAfter', 'Insert Blank', 'file-plus'),
      action('insertFromFile', 'Insert from File…', 'file-input'),
    ] },
    { id: 'extract', label: 'Extract', actions: [action('extract', 'Extract…', 'file-output')] },
  ]
}

export function FileToolbar(props: Parameters<typeof fileGroups>[0]) {
  return <ShellToolbar label="File" groups={fileGroups(props)} />
}

/**
 * The text tools. Text editing is on whenever the window is in Editing mode, so there is no
 * separate switch for it; in Viewing mode (`readOnly`) every tool here is off.
 */
export function EditToolbar({ hasDoc, editing = false, readOnly = false, boxTool = false, onToggleBoxTool, editor, families, onSignatureMenu, signatureMenuOpen = false, markupTool = null, onMarkupTool, markupColor, onMarkupColor, shapeWidth, onShapeWidth, shapeFill, onShapeFill, hasForm = false, fillingForm = false, onFillForm, highlightFields = false, onHighlightFields, onInsertImage, onMakeSearchable, onEditScan, ocrUnavailable }: {
  hasDoc: boolean
  /** A text block is open. */
  editing?: boolean
  readOnly?: boolean
  boxTool?: boolean
  onToggleBoxTool?(): void
  editor: Editor | null
  families: string[]
  onSignatureMenu?(anchor: HTMLButtonElement): void
  signatureMenuOpen?: boolean
  /** The active annotation tool; the Annotate group shows only when `onMarkupTool` is given. */
  markupTool?: MarkupTool
  onMarkupTool?(tool: Exclude<MarkupTool, null>): void
  markupColor?: Rgb
  onMarkupColor?(color: Rgb): void
  shapeWidth?: number
  onShapeWidth?(width: number): void
  shapeFill?: Rgb
  onShapeFill?(fill: Rgb | undefined): void
  /** The document has a form: the Forms group shows. */
  hasForm?: boolean
  fillingForm?: boolean
  onFillForm?(): void
  highlightFields?: boolean
  onHighlightFields?(): void
  /** A PNG or JPEG file was chosen to insert; the Insert group shows when this is given. */
  onInsertImage?(file: File): void
  onMakeSearchable?(): void
  /** Why text recognition cannot run; the scanned-page actions are disabled and explain it. */
  ocrUnavailable?: string
  onEditScan?(): void
}) {
  const toolsOff = !hasDoc || editing || readOnly
  const palette = onMarkupColor && markupTool && markupTool !== 'select' ? (
    <div className="markup-palette" role="group" aria-label={isShape(markupTool) ? 'Stroke colour' : 'Annotation colour'}>
      {PALETTE.map(({ name, rgb }) => (
        <button key={name} type="button" className="markup-swatch" aria-label={name}
          aria-pressed={!!markupColor && rgb.every((v, i) => v === markupColor[i])}
          style={{ background: `rgb(${rgb.join(',')})` }} disabled={toolsOff} onClick={() => onMarkupColor(rgb)} />
      ))}
    </div>
  ) : undefined
  const groups: ToolbarGroup[] = [{
    id: 'text',
    label: 'Text',
    textToolbar: true,
    actions: [{
      id: 'text-box', label: 'Text Box', icon: 'type', pressed: boxTool,
      onClick: () => onToggleBoxTool?.(), disabled: !hasDoc || editing || readOnly,
    }],
  }]
  if (onSignatureMenu) groups.push({
    id: 'sign', label: 'Sign', actions: [
      { id: 'add-signature', label: 'Add signature', icon: 'signature', menuOpen: signatureMenuOpen,
        onClick: (anchor) => { if (anchor) onSignatureMenu(anchor) }, disabled: toolsOff },
    ],
  })
  if (onMarkupTool) {
    const tool = (id: Exclude<MarkupTool, null>, label: string, icon: IconName) =>
      ({ id: `markup-${id}`, label, icon, pressed: markupTool === id, disabled: toolsOff, onClick: () => onMarkupTool(id) })
    groups.push({
      id: 'annotate', label: 'Annotate', actions: [
        tool('highlight', 'Highlight text', 'highlighter'),
        tool('underline', 'Underline text', 'underline'),
        tool('strikeout', 'Strike out text', 'strikethrough'),
        tool('note', 'Add note', 'sticky-note'),
        tool('freetext', 'Add free text', 'text-cursor-input'),
        tool('ink', 'Draw', 'pencil'),
        tool('select', 'Select annotations', 'mouse-pointer-2'),
      ],
      controls: isShape(markupTool) ? undefined : palette,
    })
  }
  if (onInsertImage || onMarkupTool) {
    groups.push({
      id: 'insert', label: 'Insert', actions: [
        ...(onInsertImage ? [{
          id: 'insert-image', label: 'Insert image', icon: 'image' as const, disabled: toolsOff,
          onClick: () => document.getElementById(IMAGE_INPUT_ID)?.click(),
        }] : []),
        ...(onMarkupTool ? (['line', 'arrow', 'rectangle', 'ellipse'] as const).map((kind) => ({
          id: `shape-${kind}`, label: kind[0].toUpperCase() + kind.slice(1), icon: `shape-${kind}` as const,
          disabled: toolsOff, pressed: markupTool === kind, onClick: () => onMarkupTool(kind),
        })) : []),
      ],
      controls: (
        <>
          {onInsertImage && <input id={IMAGE_INPUT_ID} type="file" hidden aria-label="Image file" accept="image/png,image/jpeg,.png,.jpg,.jpeg"
            onChange={(event) => {
              const file = event.target.files?.[0]
              event.target.value = ''
              if (file) onInsertImage(file)
            }} />}
          {isShape(markupTool) && onShapeFill && (
            <>{palette}<ShapeStyle width={shapeWidth} onWidth={onShapeWidth}
              closed={isClosedShape(markupTool)} fill={shapeFill} disabled={toolsOff} onFill={onShapeFill} /></>
          )}
        </>
      ),
    })
  }
  if (hasForm && onFillForm && onHighlightFields) {
    const off = !hasDoc || editing || readOnly
    groups.push({
      id: 'forms', label: 'Forms', actions: [
        { id: 'fill-form', label: 'Fill form', icon: 'text-cursor-input', pressed: fillingForm, disabled: off, onClick: onFillForm },
        { id: 'highlight-fields', label: 'Highlight fields', icon: 'highlighter', pressed: highlightFields, disabled: !hasDoc, onClick: onHighlightFields },
      ],
    })
  }
  if (onMakeSearchable || onEditScan) groups.push({
    id: 'ocr', label: 'Scanned pages', actions: [
      ...(onMakeSearchable ? [{
        id: 'make-searchable', label: 'Make searchable…', icon: 'scan-search' as const,
        disabled: toolsOff || !!ocrUnavailable, onClick: onMakeSearchable,
        title: ocrUnavailable,
      }] : []),
      ...(onEditScan ? [{
        id: 'edit-scan', label: 'Edit scanned text…', icon: 'text-cursor-input' as const,
        disabled: toolsOff || !!ocrUnavailable, onClick: onEditScan,
        title: ocrUnavailable,
      }] : []),
    ],
  })
  const formatting = [
    ['type', 'Font and style'],
    ['emphasis', 'Character formatting'],
    ['paragraph', 'Paragraph formatting'],
  ] as const
  const activeEditor = hasDoc && !readOnly ? editor : null
  return <>
    <ShellToolbar label="Edit" groups={groups} iconTools />
    <div className="shell-text-styling" role="group" aria-label="Text styling" data-text-toolbar="">
      {formatting.map(([section, label]) => (
        <div key={section} role="group" aria-label={label} data-text-toolbar="">
          <TextEditControls editor={activeEditor} families={families} section={section} />
        </div>
      ))}
      <StylePicker editor={activeEditor} />
    </div>
  </>
}

export function PagesToolbar(actions: Parameters<typeof pagesGroups>[0]) {
  return <ShellToolbar label="Pages" groups={pagesGroups(actions)} iconTools />
}
