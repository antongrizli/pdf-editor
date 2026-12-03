import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { StrictMode } from 'react'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { confirm } from '@tauri-apps/plugin-dialog'
import App from './App'
import { resetStartupForTests } from './api/startup'
import type { CompressPreview, DocInfo, SearchHit, TextBlock } from './api/types'

vi.mock('@tauri-apps/api/core', async (importOriginal) => ({
  ...await importOriginal<typeof import('@tauri-apps/api/core')>(),
  invoke: vi.fn(),
}))
vi.mock('@tauri-apps/plugin-dialog', () => ({ confirm: vi.fn() }))
const win = vi.hoisted(() => ({
  label: 'main',
  closeHandler: undefined as ((event: { preventDefault(): void }) => Promise<void>) | undefined,
  events: {} as Record<string, (e: { payload: unknown }) => void>,
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    label: win.label,
    onCloseRequested: async (handler: typeof win.closeHandler) => {
      win.closeHandler = handler
      return () => {}
    },
    listen: async (name: string, handler: (e: { payload: unknown }) => void) => {
      win.events[name] = handler
      return () => {}
    },
  }),
}))

beforeEach(() => {
  localStorage.clear()
  win.label = 'main'
  win.closeHandler = undefined
  win.events = {}
  resetStartupForTests()
  vi.resetAllMocks()
  vi.stubGlobal('ResizeObserver', class {
    observe() {}
    disconnect() {}
  })
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const fileTab = () => within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'File' })

test('an empty window exposes Open and disables document actions', async () => {
  render(<App />)
  expect(screen.getByRole('button', { name: 'Open' })).toBeEnabled()
  for (const name of ['Save', 'Save As', 'Print', 'Hide sidebar', 'Undo', 'Redo', 'Zoom in', 'Zoom out', 'Fit Width']) {
    expect(screen.getByRole('button', { name })).toBeDisabled()
  }
  // A window opens in Viewing mode on the File tab, with New and Open ready.
  expect(screen.getByRole('radio', { name: 'Viewing' })).toBeChecked()
  expect(screen.getByRole('tab', { name: 'File' })).toHaveAttribute('aria-selected', 'true')
  expect(screen.getByRole('button', { name: 'New' })).toBeEnabled()
  await userEvent.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'Pages' }))
  const pages = screen.getByRole('toolbar', { name: 'Pages' })
  for (const button of within(pages).getAllByRole('button')) expect(button).toBeDisabled()
  expect(invoke).not.toHaveBeenCalled()
})

test('opens a document, keeps selection when hiding the sidebar, and updates edit state from IPC', async () => {
  const doc: DocInfo = {
    id: 1, path: '/test/example.pdf', title: 'example.pdf', encrypted: false, revision: 0, dirty: false, canUndo: false, canRedo: false,
    pages: [0, 1].map((index) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })),
  }
  vi.mocked(invoke).mockImplementation(async (command) => {
    switch (command) {
      case 'choose_open_path': return doc.path
      case 'open_document': return doc
      case 'get_outline': return []
      case 'rotate_pages': return { ...doc, revision: 1, dirty: true, canUndo: true }
      case 'undo': return { ...doc, revision: 2, canRedo: true }
      default: throw new Error(`Unexpected command: ${command}`)
    }
  })

  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  expect(await screen.findByTitle('example.pdf')).toBeInTheDocument()
  const thumb = within(screen.getByLabelText('Page thumbnails')).getByRole('option', { name: 'Go to page 2' })
  await user.click(thumb)
  expect(thumb).toHaveClass('thumb-selected')

  fireEvent.keyDown(window, { key: 's', ctrlKey: true, metaKey: true })
  expect(thumb).not.toBeVisible()
  expect(screen.getByRole('button', { name: 'Show sidebar' })).toHaveAttribute('aria-expanded', 'false')
  await user.click(screen.getByRole('button', { name: 'Show sidebar' }))
  expect(thumb).toBeVisible()
  expect(thumb).toHaveClass('thumb-selected')
  expect(invoke).not.toHaveBeenCalledWith('save_document', expect.anything())

  // Page edits need Editing mode.
  await user.click(screen.getByRole('radio', { name: 'Editing' }))
  const tools = screen.getByRole('tablist', { name: 'Tools' })
  await user.click(within(tools).getByRole('tab', { name: 'Pages' }))
  await user.click(screen.getByRole('button', { name: 'Rotate Right' }))
  expect(invoke).toHaveBeenCalledWith('rotate_pages', { doc: 1, pages: [1], quarterTurns: 1 })
  expect(await screen.findByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Undo' })).toBeEnabled()
  await user.click(screen.getByRole('button', { name: 'Undo' }))
  await waitFor(() => expect(screen.getByRole('button', { name: 'Redo' })).toBeEnabled())
  expect(screen.queryByRole('img', { name: 'Unsaved changes' })).not.toBeInTheDocument()

  fireEvent.keyDown(window, { key: 'f', metaKey: true })
  expect(screen.getByRole('searchbox', { name: 'Search' })).toHaveFocus()
})

test('sidebar rotation targets its own page and Add Pages appends after the last page', async () => {
  const doc: DocInfo = {
    id: 1, path: '/test/example.pdf', title: 'example.pdf', encrypted: false,
    revision: 0, dirty: false, canUndo: false, canRedo: false,
    pages: [0, 1].map((index) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })),
  }
  vi.mocked(invoke).mockImplementation(async (command) => {
    switch (command) {
      case 'choose_open_path': return doc.path
      case 'open_document': return doc
      case 'rotate_pages': return { ...doc, revision: 1, dirty: true }
      case 'insert_blank_page': return {
        ...doc, revision: 2, dirty: true, pages: [...doc.pages, { ...doc.pages[1], index: 2 }],
      }
      default: return []
    }
  })

  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('example.pdf')
  const strip = within(screen.getByLabelText('Page thumbnails'))
  expect(strip.getByRole('button', { name: 'Add Pages' })).toBeDisabled()
  await user.click(screen.getByRole('radio', { name: 'Editing' }))
  await user.click(strip.getByRole('option', { name: 'Go to page 1' }))
  await user.click(strip.getByRole('button', { name: 'Rotate page 2 left' }))
  expect(invoke).toHaveBeenCalledWith('rotate_pages', { doc: 1, pages: [1], quarterTurns: -1 })
  await user.click(strip.getByRole('button', { name: 'Add Pages' }))
  await user.click(screen.getByRole('menuitem', { name: 'Add Blank Page' }))
  expect(invoke).toHaveBeenCalledWith('insert_blank_page', { doc: 1, at: 2, widthPt: 612, heightPt: 792 })
  expect(await strip.findByRole('option', { name: 'Go to page 3' })).toBeInTheDocument()
})

test('Editing mode draws page overlays and explains complex blocks without editing', async () => {
  const doc: DocInfo = {
    id: 1, path: '/test/inspect.pdf', title: 'inspect.pdf', encrypted: false, revision: 2, dirty: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  const block: TextBlock = {
    id: 0, page: 0, revision: 2, rect: { x: 30, y: 60, w: 120, h: 15 },
    confidence: 0, editable: false, reasons: ['rotated'], lineHeightPt: 14.4,
    content: { paragraphs: [{
      align: 'left',
      kind: { type: 'plain' },
      runs: [{
        text: 'Sideways caption',
        style: { family: 'Helvetica', cssFamily: 'sans-serif', sizePt: 12, bold: false, italic: false, underline: false, color: '#000000' },
      }],
    }] },
  }
  vi.mocked(invoke).mockImplementation(async (command) => {
    switch (command) {
      case 'choose_open_path': return doc.path
      case 'open_document': return doc
      case 'get_outline': return []
      case 'get_text_blocks': return [block]
      default: throw new Error(`Unexpected command: ${command}`)
    }
  })
  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('inspect.pdf')
  const editing = screen.getByRole('radio', { name: 'Editing' })
  const viewing = screen.getByRole('radio', { name: 'Viewing' })
  expect(invoke).not.toHaveBeenCalledWith('get_text_blocks', expect.anything())
  await user.click(editing)
  const outline = await screen.findByRole('button', { name: 'Sideways caption' })
  expect(outline).toHaveAccessibleDescription('rotated text')
  expect(outline).toHaveStyle({ left: '40px', top: '80px' })
  await user.click(outline)
  expect(screen.getByRole('status')).toHaveTextContent('rotated text')
  expect(screen.queryByRole('img', { name: 'Unsaved changes' })).not.toBeInTheDocument()
  await user.click(viewing)
  expect(outline).not.toBeInTheDocument()
  expect(screen.queryByRole('status')).not.toBeInTheDocument()
  await user.click(editing)
  await screen.findByRole('button', { name: 'Sideways caption' })
  expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === 'get_text_blocks')).toEqual([
    ['get_text_blocks', { doc: 1, page: 0 }],
  ])
})

test.each(['fits', 'outside page', 'over character limit'])('Editing mode guards click-outside commit (%s)', async (scenario) => {
  const exceedsPage = scenario === 'outside page'
  const doc: DocInfo = {
    id: 4, path: '/test/editor.pdf', title: 'editor.pdf', encrypted: false, revision: 2, dirty: true, canUndo: true, canRedo: true,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  const block: TextBlock = {
    id: 0, page: 0, revision: 2, rect: { x: 30, y: 60, w: 120, h: 15 },
    confidence: 1, editable: true, reasons: [], lineHeightPt: 14.4,
    content: { paragraphs: [{
      align: 'left', kind: { type: 'plain' }, runs: [{
        text: 'Edit this', style: { family: 'Helvetica', cssFamily: 'Helvetica, sans-serif',
          sizePt: 12, bold: false, italic: false, underline: false, color: '#000000' },
      }],
    }] },
  }
  vi.mocked(invoke).mockImplementation(async (command) => {
    switch (command) {
      case 'choose_open_path': return doc.path
      case 'open_document': return doc
      case 'get_outline': return []
      case 'get_text_blocks': return [block]
      case 'preview_text_layout': return {
        rect: { ...block.rect, h: 30 }, overlaps: [block.rect], exceedsPage,
        notices: [{ requested: 'Helvetica', substitute: 'Noto Sans', message: 'Preview substitute font.' }],
      }
      case 'edit_text_block': return { info: { ...doc, revision: 3 }, notices: [
        { requested: 'Helvetica', substitute: 'Noto Sans', message: 'A substitute font was used.' },
      ] }
      default: throw new Error(`Unexpected command: ${command}`)
    }
  })
  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('editor.pdf')
  await user.click(screen.getByRole('radio', { name: 'Editing' }))
  await user.click(await screen.findByRole('button', { name: 'Edit this' }))
  const field = await screen.findByRole('textbox', { name: 'Edit PDF text' })
  expect(screen.getByRole('button', { name: 'Undo' })).toBeDisabled()
  expect(screen.getByRole('button', { name: 'Redo' })).toBeDisabled()
  fireEvent.keyDown(field, { key: 'z', metaKey: true })
  expect(invoke).not.toHaveBeenCalledWith('undo', expect.anything())
  if (scenario === 'over character limit') {
    field.focus()
    await user.paste('😀'.repeat(10_001))
    expect(await screen.findByText(/A text block can contain up to 10,000 characters/)).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Done' })).toBeDisabled()
    await user.click(screen.getByTestId('pageview'))
    expect(invoke).not.toHaveBeenCalledWith('edit_text_block', expect.anything())
    await user.click(field)
    await user.keyboard('{Control>}a{/Control}')
    await user.paste('😀'.repeat(10_000))
    await waitFor(() => expect(screen.getByRole('button', { name: 'Done' })).toBeEnabled())
    return
  }
  await user.type(field, ' again')
  expect(await screen.findByRole('note')).toHaveTextContent('Preview substitute font.')
  expect(screen.getByText('The edited text overlaps content below.')).toBeInTheDocument()
  await user.click(screen.getByTestId('pageview'))
  if (exceedsPage) {
    expect(await screen.findByText('The text does not fit on the page. Shorten it or make it smaller.')).toBeInTheDocument()
    expect(screen.getByRole('textbox', { name: 'Edit PDF text' })).toBeInTheDocument()
    expect(invoke).not.toHaveBeenCalledWith('edit_text_block', expect.anything())
    return
  }
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('edit_text_block', expect.objectContaining({
    doc: 4, page: 0, block: 0, revision: 2, content: expect.objectContaining({ type: 'doc' }),
  })))
  expect(await screen.findByText('A substitute font was used.')).toBeInTheDocument()
  expect(screen.queryByRole('textbox', { name: 'Edit PDF text' })).not.toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Undo' })).toBeEnabled()
})

describe('an open text block', () => {
  const doc: DocInfo = {
    id: 7, path: '/test/lifecycle.pdf', title: 'lifecycle.pdf', encrypted: false, revision: 2, dirty: false, canUndo: true, canRedo: false,
    pages: [0, 1].map((index) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })),
  }
  const other: DocInfo = { ...doc, id: 8, path: '/test/other.pdf', title: 'other.pdf', revision: 0, canUndo: false }
  const block: TextBlock = {
    id: 0, page: 0, revision: 2, rect: { x: 30, y: 60, w: 120, h: 15 },
    confidence: 1, editable: true, reasons: [], lineHeightPt: 14.4,
    content: { paragraphs: [{
      align: 'left', kind: { type: 'plain' }, runs: [{
        text: 'Edit this', style: { family: 'Helvetica', cssFamily: 'Helvetica, sans-serif',
          sizePt: 12, bold: false, italic: false, underline: false, color: '#000000' },
      }],
    }] },
  }

  function deferred<T>() {
    let resolve!: (value: T) => void
    const promise = new Promise<T>((r) => { resolve = r })
    return { promise, resolve }
  }

  function mockCore(overrides: Record<string, () => unknown> = {}) {
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command in overrides) return overrides[command]()
      switch (command) {
        case 'choose_open_path': return doc.path
        case 'open_document': return doc
        case 'close_document': return undefined
        case 'get_outline': return []
        case 'list_font_families': return []
        case 'get_text_blocks': return [block]
        case 'preview_text_layout': return { rect: block.rect, overlaps: [], exceedsPage: false, notices: [] }
        case 'edit_text_block': return { info: { ...doc, revision: 3, dirty: true }, notices: [] }
        case 'save_document': return { path: doc.path, encryptionDropped: false }
        case 'document_info': return doc
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
  }

  const calls = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name)

  async function openBlock(user = userEvent.setup()) {
    if (!screen.queryByTitle('lifecycle.pdf')) {
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('lifecycle.pdf')
    }
    const editing = screen.getByRole('radio', { name: 'Editing' })
    if (!(editing as HTMLInputElement).checked) await user.click(editing)
    await user.click(await screen.findByRole('button', { name: 'Edit this' }))
    const field = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    await user.type(field, ' again')
    return { user, field }
  }

  const noEditor = () => expect(screen.queryByRole('textbox', { name: 'Edit PDF text' })).not.toBeInTheDocument()

  test('dragging the right handle previews and commits the text in the new frame', async () => {
    vi.stubGlobal('PointerEvent', MouseEvent)
    mockCore()
    render(<App />)
    await openBlock()
    const handle = await screen.findByRole('separator', { name: 'Resize width (right)' })
    handle.setPointerCapture = vi.fn()
    handle.releasePointerCapture = vi.fn()
    fireEvent.pointerDown(handle, { clientX: 400, clientY: 100, button: 0, pointerId: 1 })
    fireEvent.pointerMove(handle, { clientX: 460, clientY: 100, pointerId: 1 })
    fireEvent.pointerUp(handle, { clientX: 460, clientY: 100, pointerId: 1 })
    await waitFor(() => {
      const framed = calls('preview_text_layout').filter(([, args]) => (args as { frame: unknown }).frame !== null)
      expect(framed.length).toBeGreaterThan(0)
    })
    const user = userEvent.setup()
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('edit_text_block')).toHaveLength(1))
    const sent = calls('edit_text_block')[0][1] as { frame: { x: number; y: number; w: number; h: number } | null }
    expect(sent.frame).not.toBeNull()
    expect(sent.frame?.w).toBeGreaterThan(block.rect.w)
    expect(sent.frame?.x).toBe(block.rect.x)
    vi.unstubAllGlobals()
  })

  test('Done after a drag checks the dragged frame instead of trusting an older preview', async () => {
    vi.stubGlobal('PointerEvent', MouseEvent)
    mockCore()
    const base = vi.mocked(invoke).getMockImplementation()!
    let framedPreviews = 0
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'preview_text_layout' && (args as { frame: unknown }).frame) {
        // The first answer (the drag) fits; the check at Done says the text no longer fits.
        const fits = ++framedPreviews === 1
        return { rect: block.rect, overlaps: [], exceedsPage: !fits, overflowsFrame: false, notices: [] }
      }
      return base(command, args)
    })
    render(<App />)
    await openBlock()
    const handle = await screen.findByRole('separator', { name: 'Resize width (right)' })
    handle.setPointerCapture = vi.fn()
    handle.releasePointerCapture = vi.fn()
    fireEvent.pointerDown(handle, { clientX: 400, clientY: 100, button: 0, pointerId: 1 })
    fireEvent.pointerMove(handle, { clientX: 460, clientY: 100, pointerId: 1 })
    fireEvent.pointerUp(handle, { clientX: 460, clientY: 100, pointerId: 1 })
    await waitFor(() => expect(framedPreviews).toBe(1))
    await userEvent.setup().click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(framedPreviews).toBeGreaterThanOrEqual(2))
    expect(calls('edit_text_block')).toEqual([])
    vi.unstubAllGlobals()
  })

  test('the Format panel shows the open block and its width edit is committed as a frame', async () => {
    mockCore()
    render(<App />)
    const { user } = await openBlock()
    const panel = screen.getByRole('complementary', { name: 'Format panel' })
    expect(within(panel).getByLabelText('X')).toHaveValue(block.rect.x.toFixed(1))
    expect(within(panel).getByLabelText('Width')).toHaveValue(block.rect.w.toFixed(1))
    fireEvent.change(within(panel).getByLabelText('Width'), { target: { value: '200' } })
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('edit_text_block')).toHaveLength(1))
    const sent = calls('edit_text_block')[0][1] as { frame: { w: number } | null }
    expect(sent.frame?.w).toBe(200)
  })

  test('the Format panel is disabled until a block is open and can be hidden', async () => {
    mockCore()
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    expect(screen.getByLabelText('Width')).toBeDisabled()
    await user.click(screen.getByRole('button', { name: 'Hide format panel' }))
    expect(screen.queryByLabelText('Width')).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Show format panel' }))
    expect(screen.getByLabelText('Width')).toBeInTheDocument()
  })

  test('Viewing is the default and turns off every editing tool; Editing opens the Edit tab with text editing on', async () => {
    mockCore()
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    // Every opened document starts in Viewing.
    expect(screen.getByRole('radio', { name: 'Viewing' })).toBeChecked()
    const tools = screen.getByRole('tablist', { name: 'Tools' })
    await user.click(within(tools).getByRole('tab', { name: 'Edit' }))
    expect(screen.getByRole('button', { name: 'Text Box' })).toBeDisabled()
    expect(screen.queryByRole('button', { name: 'Edit Text' })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Undo' })).toBeDisabled()
    await user.click(within(tools).getByRole('tab', { name: 'Pages' }))
    expect(screen.getByRole('button', { name: 'Rotate Left' })).toBeDisabled()
    // Reading tools still work.
    expect(screen.getByRole('button', { name: 'Zoom in' })).toBeEnabled()
    // Editing turns text editing on without any further switch, and shows the Edit tab.
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    expect(within(tools).getByRole('tab', { name: 'Edit' })).toHaveAttribute('aria-selected', 'true')
    expect(screen.getByRole('button', { name: 'Text Box' })).toBeEnabled()
    expect(await screen.findByRole('button', { name: 'Edit this' })).toBeInTheDocument()
    await user.click(within(tools).getByRole('tab', { name: 'Pages' }))
    expect(screen.getByRole('button', { name: 'Rotate Left' })).toBeEnabled()
    // Back to Viewing: the text overlays go and the File tab returns.
    await user.click(within(tools).getByRole('tab', { name: 'Edit' }))
    await user.click(screen.getByRole('radio', { name: 'Viewing' }))
    expect(within(tools).getByRole('tab', { name: 'File' })).toHaveAttribute('aria-selected', 'true')
    expect(screen.queryByRole('button', { name: 'Edit this' })).not.toBeInTheDocument()
  })

  test('Viewing cannot be chosen while a text edit is open, so typed text is never thrown away', async () => {
    mockCore()
    render(<App />)
    const { user } = await openBlock()
    const viewing = screen.getByRole('radio', { name: 'Viewing' })
    expect(viewing).toBeDisabled()
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('edit_text_block')).toHaveLength(1))
    await waitFor(() => expect(screen.getByRole('radio', { name: 'Viewing' })).toBeEnabled())
  })

  const cellTable = {
    id: 0, page: 0, revision: 2, rect: { x: 30, y: 60, w: 280, h: 15 }, rows: 2, cols: 2,
    cells: [
      { row: 0, col: 0, block: 0, rect: { x: 30, y: 60, w: 200, h: 15 } },
      { row: 0, col: 1, block: 1, rect: { x: 250, y: 60, w: 60, h: 15 } },
    ],
  }
  const neighbour: TextBlock = {
    ...block, id: 1, rect: { x: 250, y: 60, w: 60, h: 15 },
    content: { paragraphs: [{ ...block.content.paragraphs[0], runs: [{ ...block.content.paragraphs[0].runs[0], text: 'Other cell' }] }] },
  }

  test('an edited table cell is laid out in the room its column gives it', async () => {
    mockCore({ get_text_blocks: () => [block, neighbour], get_text_tables: () => [cellTable] })
    render(<App />)
    const { user } = await openBlock()
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('edit_text_block')).toHaveLength(1))
    expect((calls('edit_text_block')[0][1] as { frame: unknown }).frame).toEqual({ x: 30, y: 60, w: 200, h: 15 })
  })

  test('a ruled cell keeps the text where it is and only extends to the cell\u2019s right edge', async () => {
    // The drawn cell starts to the left of the text (right-aligned numbers, padding).
    const ruled = { ...cellTable, cells: [
      { row: 0, col: 0, block: 0, rect: { x: 10, y: 55, w: 220, h: 30 } },
      { row: 0, col: 1, block: 1, rect: { x: 230, y: 55, w: 80, h: 30 } },
    ] }
    mockCore({ get_text_blocks: () => [block, neighbour], get_text_tables: () => [ruled] })
    render(<App />)
    const { user } = await openBlock()
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('edit_text_block')).toHaveLength(1))
    // The block is at x 30, y 60, 15 high: the text stays there and may grow to the cell's right edge (230).
    expect((calls('edit_text_block')[0][1] as { frame: unknown }).frame).toEqual({ x: 30, y: 60, w: 200, h: 15 })
  })

  test('an unedited table cell closes without an edit', async () => {
    mockCore({ get_text_blocks: () => [block, neighbour], get_text_tables: () => [cellTable] })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await user.click(await screen.findByRole('button', { name: 'Edit this' }))
    await screen.findByRole('textbox', { name: 'Edit PDF text' })
    await user.click(screen.getByRole('button', { name: 'Done' }))
    noEditor()
    expect(calls('edit_text_block')).toEqual([])
  })

  test('a table cell has no move or resize handles and its panel fields are disabled', async () => {
    mockCore({ get_text_blocks: () => [block, neighbour], get_text_tables: () => [cellTable] })
    render(<App />)
    await openBlock()
    expect(screen.queryByRole('separator', { name: 'Move text area' })).not.toBeInTheDocument()
    expect(screen.getByLabelText('Width')).toBeDisabled()
  })

  test('a table cell entry that would run into the row below cannot be committed', async () => {
    mockCore({ get_text_blocks: () => [block, neighbour], get_text_tables: () => [cellTable] })
    const base = vi.mocked(invoke).getMockImplementation()!
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'preview_text_layout' && (args as { frame: unknown }).frame) {
        return { rect: { ...block.rect, h: 45 }, overlaps: [], exceedsPage: false, overflowsFrame: true, notices: [] }
      }
      return base(command, args)
    })
    render(<App />)
    const { user } = await openBlock()
    await waitFor(() => expect(screen.getByRole('button', { name: 'Done' })).toBeDisabled())
    await user.click(screen.getByRole('button', { name: 'Done' }))
    expect(calls('edit_text_block')).toEqual([])
  })

  const unmapped: TextBlock = {
    ...block, editable: false, confidence: 0, reasons: ['sourceUnmapped'], replaceRect: { x: 30, y: 60, w: 200, h: 15 },
    content: { paragraphs: [{ ...block.content.paragraphs[0], runs: [{ ...block.content.paragraphs[0].runs[0], text: 'Locked text' }] }] },
  }
  const replaceOutcome = () => ({ info: { ...doc, revision: 3, dirty: true }, notices: [] })

  test('a block the editor cannot rewrite opens for editing with no warning and is replaced behind the scenes', async () => {
    mockCore({ get_text_blocks: () => [unmapped], replace_unmapped_block: replaceOutcome })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await user.click(await screen.findByRole('button', { name: 'Locked text' }))
    // No warning and no extra step: the block simply opens for editing.
    expect(screen.queryByRole('status')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Replace as text box' })).not.toBeInTheDocument()
    const field = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    expect(screen.getByRole('separator', { name: 'Move text area' })).toBeInTheDocument()
    await user.type(field, ' changed')
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('replace_unmapped_block')).toHaveLength(1))
    expect(calls('edit_text_block')).toEqual([])
    expect(calls('replace_unmapped_block')[0][1]).toMatchObject({ doc: doc.id, page: 0, block: 0, revision: 2 })
    // Not dragged: the box the detector offered is sent explicitly.
    expect(calls('replace_unmapped_block')[0][1]).toMatchObject({ frame: { x: 30, y: 60, w: 200, h: 15 } })
  })

  test('a block being replaced can be moved and resized, and the dragged frame is what gets written', async () => {
    vi.stubGlobal('PointerEvent', MouseEvent)
    mockCore({
      get_text_blocks: () => [unmapped],
      replace_unmapped_block: replaceOutcome,
      preview_text_box: () => ({ rect: unmapped.replaceRect, overlaps: [], exceedsPage: false, overflowsFrame: false, notices: [] }),
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await user.click(await screen.findByRole('button', { name: 'Locked text' }))
    await screen.findByRole('textbox', { name: 'Edit PDF text' })
    // The panel shows the box the text will be written into.
    expect(screen.getByLabelText('Width')).toHaveValue('200.0')
    const handle = screen.getByRole('separator', { name: 'Resize width (right)' })
    handle.setPointerCapture = vi.fn()
    handle.releasePointerCapture = vi.fn()
    fireEvent.pointerDown(handle, { clientX: 400, clientY: 100, button: 0, pointerId: 1 })
    fireEvent.pointerMove(handle, { clientX: 460, clientY: 100, pointerId: 1 })
    fireEvent.pointerUp(handle, { clientX: 460, clientY: 100, pointerId: 1 })
    await waitFor(() => expect(calls('preview_text_box').length).toBeGreaterThan(0))
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('replace_unmapped_block')).toHaveLength(1))
    const sent = calls('replace_unmapped_block')[0][1] as { frame: { x: number; w: number } }
    expect(sent.frame.x).toBe(30)
    expect(sent.frame.w).toBeGreaterThan(200)
    vi.unstubAllGlobals()
  })

  test('while replacing, the block\u2019s own old text is not reported as overlapping content', async () => {
    mockCore({
      get_text_blocks: () => [unmapped],
      replace_unmapped_block: replaceOutcome,
      preview_text_box: () => ({ rect: unmapped.replaceRect, overlaps: [unmapped.rect], exceedsPage: false, overflowsFrame: false, notices: [] }),
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await user.click(await screen.findByRole('button', { name: 'Locked text' }))
    const field = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    await user.type(field, ' more')
    await waitFor(() => expect(calls('preview_text_box').length).toBeGreaterThan(0))
    await new Promise((resolve) => setTimeout(resolve, 300))
    expect(screen.queryByText('The edited text overlaps content below.')).not.toBeInTheDocument()
  })

  test('an unchanged replaced block closes without an edit, and other complex blocks still explain themselves', async () => {
    mockCore({ get_text_blocks: () => [unmapped, { ...unmapped, id: 1, reasons: ['rotated'], rect: { x: 30, y: 120, w: 100, h: 15 },
      content: { paragraphs: [{ ...unmapped.content.paragraphs[0], runs: [{ ...unmapped.content.paragraphs[0].runs[0], text: 'Turned text' }] }] } }] })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await user.click(await screen.findByRole('button', { name: 'Turned text' }))
    // A block that is complex for another reason still explains why it cannot be edited.
    expect(screen.getByRole('status')).toHaveTextContent('rotated text')
    expect(screen.queryByRole('button', { name: 'Replace as text box' })).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Locked text' }))
    await screen.findByRole('textbox', { name: 'Edit PDF text' })
    expect(screen.queryByRole('status')).not.toBeInTheDocument() // the warning for the other block is gone
    await user.click(screen.getByRole('button', { name: 'Done' }))
    noEditor()
    expect(calls('replace_unmapped_block')).toEqual([])
  })

  test('a third-party OCR block keeps using the guarded replacement path', async () => {
    mockCore({ get_text_blocks: () => [{ ...unmapped, reasons: ['invisibleText'], scanPatch: unmapped.rect }], replace_unmapped_block: replaceOutcome })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await user.click(await screen.findByRole('button', { name: 'Locked text' }))
    const field = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    expect(screen.getByRole('status')).toHaveTextContent('covers the highlighted area of the scan')
    await user.type(field, ' corrected')
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('replace_unmapped_block')).toHaveLength(1))
    noEditor()
  })

  test('clicking rotated invisible OCR text starts scan recognition automatically', async () => {
    vi.stubGlobal('__TAURI_INTERNALS__', { transformCallback: () => 123 })
    mockCore({
      get_text_blocks: () => [{ ...unmapped, reasons: ['rotated', 'invisibleText'] }],
      scan_edit_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      prepare_scan_edit: () => ({ preparationId: 'ocr-click', lines: [{
        id: 0, text: 'Recognized safely', rect: unmapped.rect, frame: unmapped.rect, paper: [244, 240, 222], sizePt: 12,
      }] }),
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await screen.findByRole('button', { name: 'Edit scanned text…' })
    await user.click(await screen.findByRole('button', { name: 'Locked text' }))
    await user.click(await screen.findByRole('button', { name: 'Recognized safely' }))
    expect(await screen.findByRole('textbox', { name: 'Edit PDF text' })).toHaveTextContent('Recognized safely')
    expect(calls('prepare_scan_edit')[0][1]).toMatchObject({ doc: doc.id, page: 0, languages: [] })
    expect(calls('ocr_languages')).toEqual([])
    expect(calls('replace_unmapped_block')).toEqual([])
    vi.unstubAllGlobals()
  })

  test('opening another block after a commit does not read the previous, destroyed editor', async () => {
    let revision = block.revision
    const at = (b: TextBlock) => ({ ...b, revision })
    mockCore({
      get_text_blocks: () => [at(block), at(neighbour)],
      edit_text_block: () => { revision += 1; return { info: { ...doc, revision, dirty: true }, notices: [] } },
    })
    const base = vi.mocked(invoke).getMockImplementation()!
    vi.mocked(invoke).mockImplementation(async (command, args) => (command === 'open_document' || command === 'document_info'
      ? { ...doc, revision } : base(command, args)))
    render(<App />)
    const { user } = await openBlock()
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('edit_text_block')).toHaveLength(1))
    noEditor()
    // The app must survive opening the next block, and show its editor and word count.
    await user.click(await screen.findByRole('button', { name: 'Other cell' }))
    expect(await screen.findByRole('textbox', { name: 'Edit PDF text' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Text Box' })).toBeInTheDocument()
    expect(screen.getByText('2 words')).toBeInTheDocument()
  })

  async function openAndPrint(user = userEvent.setup()) {
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    return user
  }
  const sheetImages = () => [...document.querySelectorAll('.print-sheet img')] as HTMLImageElement[]

  test('Print renders the pages into a print-only sheet and opens the print dialog once they have loaded', async () => {
    mockCore({ print_window: () => undefined })
    render(<App />)
    const user = await openAndPrint()
    expect(document.querySelector('.print-sheet')).toBeNull()
    await user.click(screen.getByRole('button', { name: 'Print' }))
    const images = sheetImages()
    expect(images).toHaveLength(doc.pages.length)
    expect(calls('print_window')).toEqual([]) // not before the pages are ready
    for (const image of images) fireEvent.load(image)
    await waitFor(() => expect(calls('print_window')).toHaveLength(1))
    // The native dialog does not block, so the sheet stays until the user next touches the window.
    expect(document.querySelector('.print-sheet')).not.toBeNull()
    fireEvent.pointerDown(document.body)
    await waitFor(() => expect(document.querySelector('.print-sheet')).toBeNull())
  })

  test('⌘P prints too, and Print does not need Editing mode', async () => {
    mockCore({ print_window: () => undefined })
    render(<App />)
    await openAndPrint()
    expect(screen.getByRole('radio', { name: 'Viewing' })).toBeChecked()
    fireEvent.keyDown(window, { key: 'p', metaKey: true })
    expect(sheetImages()).toHaveLength(doc.pages.length)
  })

  test('a failed page render cancels printing and allows a retry', async () => {
    mockCore({ print_window: () => undefined })
    render(<App />)
    const user = await openAndPrint()
    const print = screen.getByRole('button', { name: 'Print' })
    await user.click(print)
    const [first, ...rest] = sheetImages()
    fireEvent.error(first)
    for (const image of rest) fireEvent.load(image)
    expect(calls('print_window')).toHaveLength(0)
    expect(screen.getByText('Could not render page 1 for printing. Try printing again.')).toBeInTheDocument()
    expect(sheetImages()).toHaveLength(0)

    await user.click(print)
    for (const image of sheetImages()) fireEvent.load(image)
    expect(calls('print_window')).toHaveLength(1)
  })

  test('the first Command-P after the print dialog closes starts a fresh print', async () => {
    mockCore({ print_window: () => undefined })
    render(<App />)
    await openAndPrint()
    fireEvent.keyDown(window, { key: 'p', metaKey: true })
    const first = sheetImages()
    for (const image of first) fireEvent.load(image)
    expect(calls('print_window')).toHaveLength(1)

    fireEvent.keyDown(window, { key: 'p', metaKey: true })
    const second = sheetImages()
    expect(second).toHaveLength(first.length)
    expect(second[0]).not.toBe(first[0])
    for (const image of second) fireEvent.load(image)
    expect(calls('print_window')).toHaveLength(2)
  })

  test('a document over the page limit is not printed and says why', async () => {
    const long = { ...doc, pages: Array.from({ length: 101 }, (_, index) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })) }
    mockCore({ open_document: () => long, document_info: () => long, print_window: () => undefined })
    render(<App />)
    const user = await openAndPrint()
    await user.click(screen.getByRole('button', { name: 'Print' }))
    expect(screen.getByText(/Printing is limited to 100 pages/)).toBeInTheDocument()
    expect(document.querySelector('.print-sheet')).toBeNull()
    expect(calls('print_window')).toEqual([])
  })

  test('a block that is not dragged is committed without a frame', async () => {
    mockCore()
    render(<App />)
    const { user } = await openBlock()
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('edit_text_block')).toHaveLength(1))
    expect((calls('edit_text_block')[0][1] as { frame: unknown }).frame).toBeNull()
  })

  test('opening another document cancels the open block without committing', async () => {
    const pick = deferred<string>()
    let opens = 0
    mockCore({
      choose_open_path: () => (opens++ === 0 ? doc.path : pick.promise),
      open_document: () => (opens === 1 ? doc : other),
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('lifecycle.pdf')
    // The native picker is modal, but a pick that resolves after a block opened must still win.
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await openBlock(user)
    pick.resolve(other.path ?? "")
    expect(await screen.findByTitle('other.pdf')).toBeInTheDocument()
    noEditor()
    expect(calls('edit_text_block')).toEqual([])
  })

  test('switching tabs cancels the open block without committing', async () => {
    mockCore()
    render(<App />)
    const { user } = await openBlock()
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'Pages' }))
    noEditor()
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'Edit' }))
    await openBlock(user)
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'File' }))
    noEditor()
    expect(calls('edit_text_block')).toEqual([])
    expect(screen.queryByRole('img', { name: 'Unsaved changes' })).not.toBeInTheDocument()
  })

  test('closing the window cancels the open block without committing or asking', async () => {
    mockCore()
    render(<App />)
    await openBlock()
    const preventDefault = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault }))
    noEditor()
    expect(preventDefault).not.toHaveBeenCalled()
    expect(calls('edit_text_block')).toEqual([])
  })

  test('closing the window during an in-flight commit is held with a banner, then asks', async () => {
    const edit = deferred<unknown>()
    mockCore({ edit_text_block: () => edit.promise })
    vi.mocked(confirm).mockResolvedValue(false)
    render(<App />)
    const { user } = await openBlock()
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('edit_text_block')).toHaveLength(1))
    const held = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault: held }))
    expect(held).toHaveBeenCalled()
    expect(screen.getByText(/An edit is still being applied/)).toBeInTheDocument()
    expect(confirm).not.toHaveBeenCalled()
    edit.resolve({ info: { ...doc, revision: 3, dirty: true }, notices: [] })
    expect(await screen.findByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument()
    // The landed edit is unsaved, so the next close asks before discarding it.
    const asked = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault: asked }))
    expect(confirm).toHaveBeenCalledTimes(1)
    expect(asked).toHaveBeenCalled()
  })

  test('a close the user declines keeps the open block', async () => {
    mockCore({ open_document: () => ({ ...doc, dirty: true }) })
    vi.mocked(confirm).mockResolvedValue(false)
    render(<App />)
    const { field } = await openBlock()
    const preventDefault = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault }))
    expect(preventDefault).toHaveBeenCalled()
    expect(confirm).toHaveBeenCalledTimes(1)
    expect(screen.getByRole('textbox', { name: 'Edit PDF text' })).toBe(field)
    expect(field).toHaveTextContent(/again/)
    expect(calls('edit_text_block')).toEqual([])
  })

  test('overlay follows zoom changes', async () => {
    mockCore()
    render(<App />)
    const { user, field } = await openBlock()
    const overlay = field.closest<HTMLElement>('.block-editor')
    expect(overlay).toHaveStyle({ left: '40px', top: '80px' })
    await user.click(screen.getByRole('button', { name: 'Zoom in' }))
    const zoom = parseInt(screen.getByLabelText('Zoom level').textContent ?? '', 10) / 100
    expect(zoom).toBeGreaterThan(1)
    const moved = screen.getByRole('textbox', { name: 'Edit PDF text' }).closest<HTMLElement>('.block-editor')
    expect(moved).toHaveStyle({ left: `${40 * zoom}px`, top: `${80 * zoom}px` })
    expect(moved).toHaveTextContent(/again/)
  })

  test('Undo/Redo, page actions, Open and Save are disabled while a block is open and re-enabled after', async () => {
    mockCore()
    render(<App />)
    const { user, field } = await openBlock()
    expect(screen.getByRole('button', { name: 'Undo' })).toBeDisabled()
    for (const key of ['s', 'o', 'z']) fireEvent.keyDown(window, { key, metaKey: true })
    fireEvent.keyDown(window, { key: 's', metaKey: true, shiftKey: true })
    const thumb = within(screen.getByLabelText('Page thumbnails')).getByRole('option', { name: 'Go to page 1' })
    fireEvent.contextMenu(thumb)
    expect(screen.queryByRole('menu', { name: 'Page actions' })).not.toBeInTheDocument()
    expect(calls('save_document')).toEqual([])
    expect(calls('choose_open_path')).toHaveLength(1)
    expect(calls('undo')).toEqual([])
    expect(field).toHaveTextContent(/again/)

    await user.keyboard('{Escape}')
    noEditor()
    expect(screen.getByRole('button', { name: 'Undo' })).toBeEnabled()
    // File commands live on the File tab; with no block open they are ready.
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'File' }))
    for (const name of ['Open', 'Save', 'Save As']) expect(screen.getByRole('button', { name })).toBeEnabled()
    fireEvent.contextMenu(thumb)
    expect(screen.getByRole('menu', { name: 'Page actions' })).toBeInTheDocument()
  })

  test('Cancel is disabled while a commit is in flight, and the edit lands even if the tab changes', async () => {
    const edit = deferred<unknown>()
    mockCore({ edit_text_block: () => edit.promise })
    render(<App />)
    const { user } = await openBlock()
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('edit_text_block')).toHaveLength(1))
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Done' })).toBeDisabled()
    await user.keyboard('{Escape}')
    expect(screen.getByRole('textbox', { name: 'Edit PDF text' })).toBeInTheDocument()
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'Pages' }))
    noEditor()
    edit.resolve({ info: { ...doc, revision: 3, dirty: true }, notices: [] })
    expect(await screen.findByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Undo' })).toBeEnabled()
  })
})

test('New creates an untitled document and Save routes through Save As', async () => {
  const untitled = {
    id: 31, path: null, title: 'Untitled', revision: 0, dirty: false, encrypted: false,
    canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 595.28, heightPt: 841.89, rotationDeg: 0 }],
  }
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === 'new_document') return untitled
    if (command === 'get_outline') return []
    if (command === 'choose_save_path') return null
    throw new Error('Unexpected command ' + command)
  })
  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'New' }))
  await user.click(screen.getByRole('button', { name: 'Create' }))
  expect(invoke).toHaveBeenCalledWith('new_document', { widthPt: 595.28, heightPt: 841.89, pages: 1 })
  expect(await screen.findByTitle('Untitled')).toBeInTheDocument()
  // A new document opens in Editing on the Edit tab; Save is on the File tab.
  await user.click(fileTab())
  await user.click(screen.getByRole('button', { name: 'Save' }))
  expect(invoke).toHaveBeenCalledWith('choose_save_path', { defaultPath: 'Untitled.pdf' })
  expect(invoke).not.toHaveBeenCalledWith('save_document', expect.anything())
})

test('the New shortcut and native menu open the New Document dialog', async () => {
  const user = userEvent.setup()
  render(<App />)
  fireEvent.keyDown(window, { key: 'n', metaKey: true })
  expect(screen.getByRole('dialog', { name: 'New Document' })).toBeInTheDocument()
  await user.click(screen.getByRole('button', { name: 'Cancel' }))
  await act(async () => win.events['menu-new-document']?.({ payload: null }))
  expect(screen.getByRole('dialog', { name: 'New Document' })).toBeInTheDocument()
})

test('New asks before discarding a dirty untitled document', async () => {
  const doc = { id: 32, path: null, title: 'Untitled', revision: 1, dirty: true, encrypted: false,
    canUndo: true, canRedo: false, pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }] }
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === 'choose_open_path') return '/existing.pdf'
    if (command === 'open_document') return doc
    if (command === 'get_outline') return []
    throw new Error('Unexpected command ' + command)
  })
  vi.mocked(confirm).mockResolvedValue(false)
  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('Untitled')
  await user.click(screen.getByRole('button', { name: 'New' }))
  await user.click(screen.getByRole('button', { name: 'Create' }))
  expect(confirm).toHaveBeenCalledWith('Discard unsaved changes to Untitled?')
  expect(invoke).not.toHaveBeenCalledWith('new_document', expect.anything())
  expect(screen.getByTitle('Untitled')).toBeInTheDocument()
})

describe('untitled documents', () => {
  const untitled: DocInfo = {
    id: 31, path: null, title: 'Untitled', revision: 0, dirty: false, encrypted: false,
    canUndo: false, canRedo: false,
    pages: [0, 1].map((index) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })),
  }
  const calls = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name)
  afterEach(() => { vi.restoreAllMocks() })

  function mockCore(overrides: Record<string, (args: unknown) => unknown> = {}, doc: DocInfo = untitled) {
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command in overrides) return overrides[command](args)
      switch (command) {
        case 'new_document': return doc
        case 'get_outline': case 'get_text_blocks': return []
        case 'list_font_families': return ['Noto Sans']
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
  }

  async function create(user = userEvent.setup()) {
    await user.click(screen.getByRole('button', { name: 'New' }))
    await user.click(screen.getByRole('button', { name: 'Create' }))
    await screen.findByTitle('Untitled')
    return user
  }

  async function drawBox(user: ReturnType<typeof userEvent.setup>) {
    await user.click(screen.getByRole('button', { name: 'Text Box' }))
    const layer = screen.getAllByLabelText('Draw a text box')[0]
    const down = new MouseEvent('pointerdown', { bubbles: true, button: 0, clientX: 50, clientY: 50 })
    const up = new MouseEvent('pointerup', { bubbles: true, button: 0, clientX: 250, clientY: 90 })
    Object.defineProperty(down, 'pointerId', { value: 1 })
    Object.defineProperty(up, 'pointerId', { value: 1 })
    fireEvent(layer, down)
    fireEvent(layer, up)
    return screen.findByRole('textbox', { name: 'Edit PDF text' })
  }

  test('Save on an untitled document saves as the chosen path and retitles it', async () => {
    const saved = { ...untitled, path: '/d/Report.pdf', title: 'Report.pdf' }
    mockCore({
      choose_save_path: () => '/d/Report.pdf',
      save_document_as: () => ({ path: '/d/Report.pdf', encryptionDropped: false }),
      document_info: () => saved,
    })
    render(<App />)
    const user = await create()
    await user.click(fileTab())
    await user.click(screen.getByRole('button', { name: 'Save' }))
    expect(await screen.findByTitle('Report.pdf')).toBeInTheDocument()
    expect(invoke).toHaveBeenCalledWith('choose_save_path', { defaultPath: 'Untitled.pdf' })
    expect(invoke).toHaveBeenCalledWith('save_document_as', { doc: 31, dest: '/d/Report.pdf' })
    expect(calls('save_document')).toEqual([])
    expect(screen.queryByTitle('Untitled')).not.toBeInTheDocument()
  })

  test('closing the window with a dirty untitled document asks with its title', async () => {
    mockCore({ rotate_pages: () => ({ ...untitled, revision: 1, dirty: true, canUndo: true }) })
    vi.mocked(confirm).mockResolvedValue(false)
    render(<App />)
    const user = await create()
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'Pages' }))
    await user.click(screen.getByRole('button', { name: 'Rotate Right' }))
    await screen.findByRole('img', { name: 'Unsaved changes' })
    const preventDefault = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault }))
    expect(confirm).toHaveBeenCalledExactlyOnceWith('Discard unsaved changes to Untitled?')
    expect(preventDefault).toHaveBeenCalled()
  })

  test('closing the window with a clean untitled document does not ask', async () => {
    mockCore()
    render(<App />)
    await create()
    const preventDefault = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault }))
    expect(confirm).not.toHaveBeenCalled()
    expect(preventDefault).not.toHaveBeenCalled()
  })

  test('extracting from an untitled document suggests a name from its title', async () => {
    mockCore({ choose_save_path: () => null })
    render(<App />)
    const user = await create()
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'Pages' }))
    await user.click(screen.getByRole('button', { name: 'Extract…' }))
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('choose_save_path', { defaultPath: 'Untitled (extract).pdf' }))
    expect(calls('extract_pages')).toEqual([])
  })

  test('Text Box draws a draft on a new page and commits the typed text through insertion', async () => {
    let finish!: (value: unknown) => void
    const inserted = new Promise((resolve) => { finish = resolve })
    mockCore({
      preview_text_box: () => ({ rect: { x: 50, y: 50, w: 200, h: 15 }, overlaps: [], exceedsPage: false, notices: [] }),
      insert_text_block: () => inserted,
    })
    render(<App />)
    const user = await create()
    const field = await drawBox(user)
    expect(screen.getByRole('button', { name: 'Text Box' })).toHaveAttribute('aria-pressed', 'false')
    await user.type(field, 'Hello')
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(calls('insert_text_block')).toHaveLength(1))
    const [, args] = calls('insert_text_block')[0] as [string, { content: unknown }]
    expect(args).toEqual(expect.objectContaining({
      doc: 31, page: 0, revision: 0, rect: { x: 37.5, y: 37.5, w: 150, h: 30 },
    }))
    expect(JSON.stringify(args.content)).toContain('Hello')
    await act(async () => finish({ info: { ...untitled, revision: 1, dirty: true, canUndo: true }, notices: [] }))
    expect(await screen.findByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument()
    expect(screen.queryByRole('textbox', { name: 'Edit PDF text' })).not.toBeInTheDocument()
    expect(screen.getByRole('radio', { name: 'Editing' })).toBeChecked()
    expect(screen.getByRole('button', { name: 'Undo' })).toBeEnabled()
  })

  test('Escape leaves the Text Box tool without drawing or inserting', async () => {
    mockCore()
    render(<App />)
    const user = await create()
    await user.click(screen.getByRole('button', { name: 'Text Box' }))
    expect(screen.getByRole('button', { name: 'Text Box' })).toHaveAttribute('aria-pressed', 'true')
    expect(screen.getAllByLabelText('Draw a text box').length).toBeGreaterThan(0)
    await user.keyboard('{Escape}')
    expect(screen.getByRole('button', { name: 'Text Box' })).toHaveAttribute('aria-pressed', 'false')
    expect(screen.queryByLabelText('Draw a text box')).not.toBeInTheDocument()
    expect(screen.getByRole('radio', { name: 'Editing' })).toBeChecked()
    expect(calls('preview_text_box')).toEqual([])
    expect(calls('insert_text_block')).toEqual([])
  })

  test('the Text Box tool draws only near the current page and listens for Escape once', async () => {
    const long = { ...untitled, pages: Array.from({ length: 8 }, (_, index) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })) }
    mockCore({}, long)
    render(<App />)
    const user = await create()
    const added: EventListenerOrEventListenerObject[] = []
    const removed: EventListenerOrEventListenerObject[] = []
    const add = window.addEventListener.bind(window)
    const remove = window.removeEventListener.bind(window)
    vi.spyOn(window, 'addEventListener').mockImplementation((type, listener, options) => {
      if (type === 'keydown' && listener) added.push(listener)
      add(type, listener, options)
    })
    vi.spyOn(window, 'removeEventListener').mockImplementation((type, listener, options) => {
      if (type === 'keydown' && listener) removed.push(listener)
      remove(type, listener, options)
    })
    // The app's own shortcut handler may re-register on any render; only the Escape one is counted.
    const live = () => added.filter((listener) => !removed.includes(listener) && !String(listener).includes('matchShortcut')).length
    await user.click(screen.getByRole('button', { name: 'Text Box' }))
    expect(screen.getAllByLabelText('Draw a text box')).toHaveLength(2) // pages 0 and 1
    await user.click(screen.getByRole('button', { name: 'Zoom in' })) // re-render every page
    expect(live()).toBe(1)
    const escape = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
    act(() => { window.dispatchEvent(escape) })
    expect(escape.defaultPrevented).toBe(true)
    expect(screen.getByRole('button', { name: 'Text Box' })).toHaveAttribute('aria-pressed', 'false')
    expect(live()).toBe(0)
  })
})

test('document replacement waits for a pending New request', async () => {
  let finish!: (value: unknown) => void
  const pending = new Promise(resolve => { finish = resolve })
  vi.mocked(invoke).mockImplementation(async command => {
    if (command === 'new_document') return pending
    if (command === 'get_outline') return []
    throw new Error('Unexpected command ' + command)
  })
  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'New' }))
  await user.click(screen.getByRole('button', { name: 'Create' }))
  fireEvent.keyDown(window, { key: 'o', metaKey: true })
  expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'choose_open_path')).toBe(false)
  await act(async () => finish({ id: 34, path: null, title: 'Untitled', revision: 0,
    dirty: false, encrypted: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }] }))
})

describe('the New Document dialog and other modals', () => {
  const doc: DocInfo = {
    id: 40, path: '/test/open.pdf', title: 'open.pdf', encrypted: false, revision: 1, dirty: false, canUndo: true, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  const calls = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name)
  const newDialog = () => screen.queryByRole('dialog', { name: 'New Document' })

  test('New does not open over the password dialog', async () => {
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === 'choose_open_path') return '/test/locked.pdf'
      if (command === 'open_document') throw { kind: 'PasswordRequired' }
      throw new Error(`Unexpected command: ${command}`)
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    const password = await screen.findByRole('dialog')
    fireEvent.keyDown(window, { key: 'n', metaKey: true })
    await act(async () => win.events['menu-new-document']?.({ payload: null }))
    expect(newDialog()).not.toBeInTheDocument()
    expect(screen.getByRole('dialog')).toBe(password)
  })

  test('app shortcuts do nothing while the New dialog is open', async () => {
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === 'choose_open_path') return doc.path
      if (command === 'open_document') return doc
      if (command === 'get_outline') return []
      throw new Error(`Unexpected command: ${command}`)
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('open.pdf')
    fireEvent.keyDown(window, { key: 'n', metaKey: true })
    expect(newDialog()).toBeInTheDocument()
    for (const key of ['o', 's', 'z']) fireEvent.keyDown(window, { key, metaKey: true })
    fireEvent.keyDown(window, { key: 's', metaKey: true, shiftKey: true })
    fireEvent.keyDown(window, { key: 's', metaKey: true, ctrlKey: true })
    expect(calls('choose_open_path')).toHaveLength(1)
    expect(calls('choose_save_path')).toEqual([])
    expect(calls('save_document')).toEqual([])
    expect(calls('undo')).toEqual([])
    expect(screen.getByRole('button', { name: 'Hide sidebar' })).toBeInTheDocument()
    expect(newDialog()).toBeInTheDocument()
  })

  test('Create while an edit is being applied says so instead of doing nothing', async () => {
    let finish!: (value: unknown) => void
    const rotating = new Promise((resolve) => { finish = resolve })
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === 'choose_open_path') return doc.path
      if (command === 'open_document') return doc
      if (command === 'get_outline') return []
      if (command === 'rotate_pages') return rotating
      throw new Error(`Unexpected command: ${command}`)
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('open.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' })) // page edits need Editing mode
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'Pages' }))
    await user.click(screen.getByRole('button', { name: 'Rotate Right' }))
    fireEvent.keyDown(window, { key: 'n', metaKey: true })
    await user.click(screen.getByRole('button', { name: 'Create' }))
    expect(await screen.findByText('An edit is still being applied — try again in a moment.')).toBeInTheDocument()
    expect(calls('new_document')).toEqual([])
    expect(newDialog()).toBeInTheDocument()
    await act(async () => finish({ ...doc, revision: 2, dirty: true }))
  })
})

describe('windows', () => {
  const doc: DocInfo = {
    id: 41, path: '/d/a.pdf', title: 'a.pdf', encrypted: false, revision: 0, dirty: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  const calls = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name)

  test('a secondary window opens its startup path at load', async () => {
    win.label = 'window-2'
    vi.mocked(invoke).mockImplementation(async (command) => {
      switch (command) {
        case 'take_startup_path': return '/d/a.pdf'
        case 'open_document': return doc
        case 'get_outline': return []
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
    render(<StrictMode><App /></StrictMode>)
    expect(await screen.findByTitle('a.pdf')).toBeInTheDocument()
    expect(calls('take_startup_path')).toHaveLength(1)
    expect(calls('open_document')).toEqual([['open_document', { path: '/d/a.pdf', password: undefined }]])
  })

  test('a secondary window without a startup path stays empty', async () => {
    win.label = 'window-3'
    vi.mocked(invoke).mockResolvedValue(null)
    render(<App />)
    await waitFor(() => expect(calls('take_startup_path')).toHaveLength(1))
    expect(calls('open_document')).toEqual([])
    expect(screen.getByText(/Open a PDF/)).toBeInTheDocument()
  })

  test('the main window does not ask for a startup path', async () => {
    render(<StrictMode><App /></StrictMode>)
    await act(async () => {})
    expect(invoke).not.toHaveBeenCalled()
  })

  test('a vetoed close reports quit_cancelled', async () => {
    vi.mocked(invoke).mockImplementation(async (command) => {
      switch (command) {
        case 'choose_open_path': return doc.path
        case 'open_document': return { ...doc, dirty: true }
        case 'get_outline': return []
        case 'quit_cancelled': return undefined
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
    vi.mocked(confirm).mockResolvedValue(false)
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('a.pdf')
    const preventDefault = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault }))
    expect(preventDefault).toHaveBeenCalled()
    expect(calls('quit_cancelled')).toHaveLength(1)
  })

  test('an accepted close does not report quit_cancelled', async () => {
    vi.mocked(invoke).mockImplementation(async (command) => {
      switch (command) {
        case 'choose_open_path': return doc.path
        case 'open_document': return { ...doc, dirty: true }
        case 'get_outline': return []
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
    vi.mocked(confirm).mockResolvedValue(true)
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('a.pdf')
    const preventDefault = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault }))
    expect(preventDefault).not.toHaveBeenCalled()
    expect(calls('quit_cancelled')).toEqual([])
  })

  test('a close held for an in-flight edit also reports quit_cancelled', async () => {
    let finish!: (info: DocInfo) => void
    vi.mocked(invoke).mockImplementation(async (command) => {
      switch (command) {
        case 'choose_open_path': return doc.path
        case 'open_document': return doc
        case 'get_outline': return []
        case 'rotate_pages': return new Promise<DocInfo>((r) => { finish = r })
        case 'quit_cancelled': return undefined
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('a.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' })) // page edits need Editing mode
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'Pages' }))
    await user.click(screen.getByRole('button', { name: 'Rotate Right' }))
    await waitFor(() => expect(calls('rotate_pages')).toHaveLength(1))
    const held = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault: held }))
    expect(held).toHaveBeenCalled()
    expect(screen.getByText(/An edit is still being applied/)).toBeInTheDocument()
    expect(confirm).not.toHaveBeenCalled()
    expect(calls('quit_cancelled')).toHaveLength(1)
    await act(async () => finish({ ...doc, revision: 1, dirty: true, canUndo: true }))
  })

  test('the New menu event is heard on this window only', async () => {
    render(<App />)
    await act(async () => {})
    expect(win.events['menu-new-document']).toBeTypeOf('function')
    await act(async () => win.events['menu-new-document']?.({ payload: null }))
    expect(screen.getByRole('dialog', { name: 'New Document' })).toBeInTheDocument()
  })
})

describe('file drop', () => {
  const doc: DocInfo = {
    id: 50, path: '/test/strip.pdf', title: 'strip.pdf', encrypted: false, revision: 1, dirty: false, canUndo: false, canRedo: false,
    pages: [0, 1, 2].map((index) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })),
  }
  const block: TextBlock = {
    id: 0, page: 0, revision: 1, rect: { x: 30, y: 60, w: 120, h: 15 },
    confidence: 1, editable: true, reasons: [], lineHeightPt: 14.4,
    content: { paragraphs: [{
      align: 'left', kind: { type: 'plain' }, runs: [{
        text: 'Edit this', style: { family: 'Helvetica', cssFamily: 'Helvetica, sans-serif',
          sizePt: 12, bold: false, italic: false, underline: false, color: '#000000' },
      }],
    }] },
  }
  const calls = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name)
  const emit = (name: string, payload: unknown) => act(async () => win.events[name]?.({ payload }))
  const enter = (pdfCount = 1, x = 10, y = 10) => emit('drop-enter', { pdfCount, tooMany: false, x, y })
  const dropFiles = (paths: string[], rejected = 0) => emit('drop-files', { paths, rejected, tooMany: false, x: 10, y: 10 })
  const overlay = () => document.querySelector('.drop-overlay')
  const realHitTest = document.elementFromPoint
  afterEach(() => {
    document.elementFromPoint = realHitTest
  })

  function mockCore(overrides: Record<string, () => unknown> = {}) {
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command in overrides) return overrides[command]()
      switch (command) {
        case 'choose_open_path': return doc.path
        case 'open_document': return doc
        case 'get_outline': return []
        case 'list_font_families': return []
        case 'get_text_blocks': return [block]
        case 'preview_text_layout': return { rect: block.rect, overlaps: [], exceedsPage: false, notices: [] }
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
  }

  async function openDoc(user = userEvent.setup()) {
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('strip.pdf')
    return user
  }

  test('listens only to the app drop events, not Tauri raw drag events', async () => {
    render(<App />)
    await waitFor(() => expect(win.events['drop-files']).toBeTypeOf('function'))
    for (const name of ['drop-enter', 'drop-over', 'drop-leave']) expect(win.events[name]).toBeTypeOf('function')
    expect(Object.keys(win.events).filter((name) => name.startsWith('tauri://'))).toEqual([])
  })

  test('drag enter shows the overlay and leave hides it', async () => {
    render(<App />)
    await waitFor(() => expect(win.events['drop-enter']).toBeTypeOf('function'))
    await enter()
    const status = screen.getByText('Drop PDF to open')
    expect(status).toHaveAttribute('role', 'status')
    expect(status).toHaveClass('drop-overlay')
    await emit('drop-leave', null)
    expect(overlay()).toBeNull()
  })

  test('an enter with no PDF says so, and a drop clears the overlay', async () => {
    render(<App />)
    await waitFor(() => expect(win.events['drop-enter']).toBeTypeOf('function'))
    await enter(0)
    expect(overlay()).toHaveTextContent('Only PDF files can be dropped')
    await dropFiles([], 1)
    expect(overlay()).toBeNull()
  })

  test('a drop with no PDF shows a banner and opens nothing', async () => {
    mockCore()
    render(<App />)
    await waitFor(() => expect(win.events['drop-files']).toBeTypeOf('function'))
    await enter(0)
    await dropFiles([], 2)
    expect(screen.getByText('Only PDF files can be dropped.')).toBeInTheDocument()
    expect(calls('open_document')).toEqual([])
  })

  test('a drop while a block is open keeps the block and inserts nothing', async () => {
    mockCore()
    render(<App />)
    const user = await openDoc()
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await user.click(await screen.findByRole('button', { name: 'Edit this' }))
    const field = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    await user.type(field, ' again')
    const typed = field.textContent
    expect(typed).toContain('again')
    await enter()
    expect(overlay()).toHaveTextContent('Finish or cancel the text edit, then drop the file again.')
    await dropFiles(['/test/more.pdf'])
    expect(screen.getByText('Finish or cancel the text edit, then drop the file again.', { selector: '.banner span' }))
      .toBeInTheDocument()
    expect(screen.getByRole('textbox', { name: 'Edit PDF text' }).textContent).toBe(typed)
    expect(calls('insert_pages_from_file')).toEqual([])
    expect(calls('edit_text_block')).toEqual([])
  })

  test('a drop while the password dialog is open is refused', async () => {
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === 'choose_open_path') return '/test/locked.pdf'
      if (command === 'open_document') throw { kind: 'PasswordRequired' }
      throw new Error(`Unexpected command: ${command}`)
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    const password = await screen.findByRole('dialog')
    await dropFiles(['/test/other.pdf'])
    expect(screen.getByRole('dialog')).toBe(password)
    expect(screen.getByText('Close the open dialog, then drop the file again.')).toBeInTheDocument()
    expect(calls('open_document')).toHaveLength(1)
  })

  test('a drop while a native confirmation is pending is refused', async () => {
    const dirty = { ...doc, dirty: true }
    mockCore({ open_document: () => dirty })
    let answer!: (ok: boolean) => void
    vi.mocked(confirm).mockImplementation(() => new Promise<boolean>((r) => { answer = r }))
    render(<App />)
    const user = await openDoc()
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await waitFor(() => expect(confirm).toHaveBeenCalled())
    await dropFiles(['/test/other.pdf'])
    expect(screen.getByText('Close the open dialog, then drop the file again.')).toBeInTheDocument()
    await act(async () => answer(false))
  })

  test('the overlay is re-decided on every event, not once when the drag entered', async () => {
    mockCore()
    render(<App />)
    await waitFor(() => expect(win.events['drop-enter']).toBeTypeOf('function'))
    await enter()
    expect(overlay()).toHaveTextContent('Drop PDF to open')
    const user = await openDoc()
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await emit('drop-over', { x: 10, y: 10 })
    expect(overlay()).toHaveTextContent('Drop PDF to insert pages')
  })

  test('in Editing mode, dragging over the strip draws the drop line', async () => {
    mockCore()
    render(<App />)
    const user = await openDoc()
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    const strip = screen.getByLabelText('Page thumbnails')
    const thumb = (n: number) => within(strip).getByRole('option', { name: `Go to page ${n}` })
    thumb(1).getBoundingClientRect = () => new DOMRect(0, 0, 160, 200)
    const hit = vi.fn<(x: number, y: number) => Element | null>(() => thumb(1))
    document.elementFromPoint = hit
    await enter(1, 40, 150)
    expect(hit).toHaveBeenCalledWith(40, 150)
    expect(thumb(2)).toHaveClass('thumb-drop-before')
    expect(overlay()).toHaveTextContent('Drop PDF to insert pages')

    hit.mockReturnValue(document.body) // off the strip: no line, the drop goes to the end
    await emit('drop-over', { x: 600, y: 20 })
    expect(strip.querySelector('.thumb-drop-before, .thumb-drop-after')).toBeNull()

    hit.mockReturnValue(thumb(1))
    await emit('drop-over', { x: 40, y: 150 })
    expect(thumb(2)).toHaveClass('thumb-drop-before')
    await emit('drop-leave', null)
    expect(strip.querySelector('.thumb-drop-before, .thumb-drop-after')).toBeNull()
  })

  test('the strip line is drawn only when the drop would insert', async () => {
    mockCore()
    render(<App />)
    await openDoc()
    const strip = screen.getByLabelText('Page thumbnails')
    document.elementFromPoint = () => within(strip).getByRole('option', { name: 'Go to page 1' })
    await enter(1, 40, 150)
    expect(overlay()).toHaveTextContent('Drop PDF to open')
    expect(strip.querySelector('.thumb-drop-before, .thumb-drop-after')).toBeNull()
  })
})

describe('drop to open', () => {
  const page = { index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }
  const info = (id: number, path: string, dirty = false): DocInfo => ({
    id, path, title: path.split('/').pop()!, encrypted: false, revision: 0, dirty, canUndo: false, canRedo: false,
    pages: [page],
  })
  const here = info(60, '/test/here.pdf')
  const calls = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name)
  const order = () => vi.mocked(invoke).mock.calls.map(([command]) => command)
    .filter((c) => ['focus_window_with', 'open_document', 'open_window'].includes(c))
  const emit = (name: string, payload: unknown) => act(async () => win.events[name]?.({ payload }))
  const dropFiles = (paths: string[]) => emit('drop-files', { paths, rejected: 0, tooMany: false, x: 10, y: 10 })
  const choice = () => screen.queryByRole('dialog', { name: /^Open .*\?$/ })

  function mockCore(overrides: Record<string, (args: Record<string, unknown>) => unknown> = {}, current = here) {
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      const a = (args ?? {}) as Record<string, unknown>
      if (command in overrides) return overrides[command](a)
      switch (command) {
        case 'choose_open_path': return current.path
        case 'open_document': return a.path === current.path ? current : info(61, a.path as string)
        case 'close_document': return null
        case 'get_outline': return []
        case 'focus_window_with': return null
        case 'open_window': return null
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
  }

  async function ready() {
    render(<App />)
    await waitFor(() => expect(win.events['drop-files']).toBeTypeOf('function'))
  }

  async function openHere(user = userEvent.setup()) {
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle(here.title)
    vi.mocked(invoke).mockClear()
    return user
  }

  test('a drop on an empty window opens the first file here and the rest in new windows', async () => {
    mockCore()
    await ready()
    await dropFiles(['/d/a.pdf', '/d/b.pdf', '/d/c.pdf'])
    expect(await screen.findByTitle('a.pdf')).toBeInTheDocument()
    await waitFor(() => expect(calls('open_window')).toHaveLength(2))
    expect(calls('focus_window_with').map(([, a]) => a)).toEqual(
      ['/d/a.pdf', '/d/b.pdf', '/d/c.pdf'].map((path) => ({ path })))
    expect(calls('open_document')).toEqual([['open_document', { path: '/d/a.pdf', password: undefined }]])
    expect(calls('open_window').map(([, a]) => a)).toEqual([{ path: '/d/b.pdf' }, { path: '/d/c.pdf' }])
    expect(order()).toEqual(['focus_window_with', 'focus_window_with', 'focus_window_with',
      'open_document', 'open_window', 'open_window'])
    expect(choice()).toBeNull()
  })

  test('a drop on a window with a document asks, and Open in New Window opens it there', async () => {
    mockCore()
    await ready()
    const user = await openHere()
    await dropFiles(['/d/a.pdf'])
    const dialog = await screen.findByRole('dialog', { name: 'Open a.pdf?' })
    expect(within(dialog).getByRole('button', { name: 'Open in New Window' })).toHaveFocus()
    fireEvent.keyDown(window, { key: 'o', metaKey: true }) // app shortcuts stay off while it is up
    expect(calls('choose_open_path')).toEqual([])
    await user.click(within(dialog).getByRole('button', { name: 'Open in New Window' }))
    await waitFor(() => expect(calls('open_window')).toEqual([['open_window', { path: '/d/a.pdf' }]]))
    expect(choice()).toBeNull()
    expect(calls('open_document')).toEqual([])
    expect(screen.getByTitle('here.pdf')).toBeInTheDocument()
  })

  test('Open Here on a dirty document asks to discard first; declining keeps it', async () => {
    mockCore({}, info(60, '/test/here.pdf', true))
    vi.mocked(confirm).mockResolvedValue(false)
    await ready()
    const user = await openHere()
    await dropFiles(['/d/a.pdf'])
    await user.click(await screen.findByRole('button', { name: 'Open Here' }))
    await waitFor(() => expect(confirm).toHaveBeenCalledWith('Discard unsaved changes to here.pdf?'))
    expect(choice()).toBeNull()
    expect(calls('open_document')).toEqual([])
    expect(calls('open_window')).toEqual([])
    expect(screen.getByTitle('here.pdf')).toBeInTheDocument()
  })

  test('Open Here with several files opens the first here and the rest in new windows', async () => {
    mockCore({}, info(60, '/test/here.pdf', true))
    vi.mocked(confirm).mockResolvedValue(true)
    await ready()
    const user = await openHere()
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    await user.click(within(await screen.findByRole('dialog', { name: 'Open 2 PDFs?' }))
      .getByRole('button', { name: 'Open Here' }))
    expect(await screen.findByTitle('a.pdf')).toBeInTheDocument()
    await waitFor(() => expect(calls('open_window')).toEqual([['open_window', { path: '/d/b.pdf' }]]))
    expect(calls('close_document')).toEqual([['close_document', { doc: 60 }]])
  })

  test('Open in New Window with several files opens each in its own window', async () => {
    mockCore()
    await ready()
    const user = await openHere()
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    await user.click(await screen.findByRole('button', { name: 'Open in New Window' }))
    await waitFor(() => expect(calls('open_window').map(([, a]) => a)).toEqual([{ path: '/d/a.pdf' }, { path: '/d/b.pdf' }]))
    expect(calls('open_document')).toEqual([])
  })

  test('Cancel in the ask dialog changes nothing', async () => {
    mockCore()
    await ready()
    const user = await openHere()
    await dropFiles(['/d/a.pdf'])
    await user.click(await screen.findByRole('button', { name: 'Cancel' }))
    expect(choice()).toBeNull()
    expect(calls('open_document')).toEqual([])
    expect(calls('open_window')).toEqual([])
    expect(confirm).not.toHaveBeenCalled()
    expect(screen.getByTitle('here.pdf')).toBeInTheDocument()
  })

  test('dropping a file open in another window focuses that window and opens nothing', async () => {
    mockCore({ focus_window_with: () => 'window-2' })
    await ready()
    await openHere()
    await dropFiles(['/d/a.pdf'])
    await waitFor(() => expect(calls('focus_window_with')).toEqual([['focus_window_with', { path: '/d/a.pdf' }]]))
    expect(choice()).toBeNull()
    expect(calls('open_document')).toEqual([])
    expect(calls('open_window')).toEqual([])
    expect(document.querySelector('.banner')).toBeNull()
  })

  test('dropping the file already open here shows a banner', async () => {
    mockCore({ focus_window_with: (a) => (a.path === here.path ? 'main' : null) })
    await ready()
    await openHere()
    await dropFiles([here.path!])
    expect(await screen.findByText('here.pdf is already open.')).toBeInTheDocument()
    expect(choice()).toBeNull()
    expect(calls('open_document')).toEqual([])
  })

  test('on an empty window, a file open elsewhere is skipped and the next one opens here', async () => {
    mockCore({ focus_window_with: (a) => (a.path === '/d/a.pdf' ? 'window-2' : null) })
    await ready()
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    expect(await screen.findByTitle('b.pdf')).toBeInTheDocument()
    expect(calls('open_window')).toEqual([])
  })

  test('a drop while the discard confirmation is pending is refused', async () => {
    mockCore({}, info(60, '/test/here.pdf', true))
    let answer!: (ok: boolean) => void
    vi.mocked(confirm).mockImplementation(() => new Promise<boolean>((r) => { answer = r }))
    await ready()
    const user = await openHere()
    await dropFiles(['/d/a.pdf'])
    await user.click(await screen.findByRole('button', { name: 'Open Here' }))
    await waitFor(() => expect(confirm).toHaveBeenCalled())
    await dropFiles(['/d/b.pdf'])
    expect(screen.getByText('Close the open dialog, then drop the file again.')).toBeInTheDocument()
    expect(choice()).toBeNull()
    await act(async () => answer(true))
    expect(await screen.findByTitle('a.pdf')).toBeInTheDocument()
    expect(calls('open_document').map(([, a]) => (a as { path: string }).path)).toEqual(['/d/a.pdf'])
    expect(calls('focus_window_with').map(([, a]) => (a as { path: string }).path)).toEqual(['/d/a.pdf'])
  })

  test('a password-protected dropped file opens the password prompt', async () => {
    mockCore({
      open_document: (a) => {
        if (a.password === 'pw') return info(62, '/d/locked.pdf')
        throw { kind: 'PasswordRequired' }
      },
    })
    await ready()
    const user = userEvent.setup()
    await dropFiles(['/d/locked.pdf', '/d/b.pdf'])
    const dialog = await screen.findByRole('dialog', { name: 'Password required' })
    expect(screen.getAllByRole('dialog')).toHaveLength(1)
    await waitFor(() => expect(calls('open_window')).toEqual([['open_window', { path: '/d/b.pdf' }]]))
    await user.type(within(dialog).getByLabelText('Password'), 'pw')
    await user.click(within(dialog).getByRole('button', { name: 'Open' }))
    expect(await screen.findByTitle('locked.pdf')).toBeInTheDocument()
  })

  test('an unreadable dropped file shows a banner and changes nothing', async () => {
    mockCore({
      open_document: (a) => {
        if (a.path === here.path) return here
        throw { kind: 'InvalidPdf' }
      },
    })
    vi.mocked(confirm).mockResolvedValue(true)
    await ready()
    const user = await openHere()
    await dropFiles(['/d/bad.pdf'])
    await user.click(await screen.findByRole('button', { name: 'Open Here' }))
    expect(await screen.findByText('This file is not a valid PDF or is damaged.')).toBeInTheDocument()
    expect(screen.getByTitle('here.pdf')).toBeInTheDocument()
    expect(calls('close_document')).toEqual([])
  })

  test('a failed new window is reported', async () => {
    mockCore({ open_window: () => { throw { kind: 'InvalidRequest', message: 'no window' } } })
    await ready()
    const user = await openHere()
    await dropFiles(['/d/a.pdf'])
    await user.click(await screen.findByRole('button', { name: 'Open in New Window' }))
    expect(await screen.findByText('The request was not valid: no window')).toBeInTheDocument()
  })
})

describe('drop to insert', () => {
  const page = (index: number) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })
  const base: DocInfo = {
    id: 1, path: '/test/two.pdf', title: 'two.pdf', encrypted: false, revision: 0, dirty: false, canUndo: false, canRedo: false,
    pages: [0, 1].map(page),
  }
  /** Pages each source adds; '/d/enc.pdf' needs the password 'secret'. */
  const sizes: Record<string, number> = { '/d/a.pdf': 3, '/d/b.pdf': 2, '/d/enc.pdf': 3 }
  const calls = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name)
  const inserts = () => calls('insert_pages_from_file').map(([, a]) => {
    const { at, source, password } = a as { at: number; source: string; password?: string }
    return password === undefined ? { at, source } : { at, source, password }
  })
  const emit = (name: string, payload: unknown) => act(async () => win.events[name]?.({ payload }))
  const dropFiles = (paths: string[], x = 10, y = 10) => emit('drop-files', { paths, rejected: 0, tooMany: false, x, y })
  const strip = () => screen.getByLabelText('Page thumbnails')
  const thumb = (n: number) => within(strip()).getByRole('option', { name: `Go to page ${n}` })
  const selectedPages = () => within(strip()).getAllByRole('option')
    .flatMap((o, i) => (o.classList.contains('thumb-selected') ? [i + 1] : []))
  const realHitTest = document.elementFromPoint
  afterEach(() => {
    document.elementFromPoint = realHitTest
  })

  let current: DocInfo
  function mockCore(overrides: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
    current = base
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      const a = (args ?? {}) as Record<string, unknown>
      if (command in overrides) return overrides[command](a)
      switch (command) {
        case 'choose_open_path': return base.path
        case 'open_document': return base
        case 'get_outline': return []
        case 'list_font_families': return []
        case 'get_text_blocks': return []
        case 'undo': {
          current = { ...current, revision: current.revision + 1, pages: base.pages, canUndo: false, canRedo: true }
          return current
        }
        case 'insert_pages_from_file': {
          const source = a.source as string
          if (!(source in sizes)) throw { kind: 'InvalidPdf' }
          if (source === '/d/enc.pdf' && a.password !== 'secret') {
            throw { kind: a.password === undefined ? 'PasswordRequired' : 'WrongPassword' }
          }
          const n = sizes[source]
          const at = a.at as number
          const pages = [...current.pages.slice(0, at), ...Array.from({ length: n }, () => page(0)), ...current.pages.slice(at)]
            .map((p, i) => ({ ...p, index: i }))
          current = { ...current, revision: current.revision + 1, dirty: true, canUndo: true, pages }
          return current
        }
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
  }

  async function editTextMode() {
    render(<App />)
    await waitFor(() => expect(win.events['drop-files']).toBeTypeOf('function'))
    const user = userEvent.setup()
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('two.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    return user
  }

  test('in Editing mode a drop inserts the file at the end as one undo step', async () => {
    mockCore()
    const user = await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf'])
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(5))
    expect(inserts()).toEqual([{ at: 2, source: '/d/a.pdf' }])
    expect(calls('insert_pages_from_file')[0][1]).toMatchObject({ doc: 1 })
    expect(selectedPages()).toEqual([3, 4, 5])
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.getByRole('button', { name: 'Undo' })).toBeEnabled()
    await user.click(screen.getByRole('button', { name: 'Undo' }))
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(2))
    expect(calls('undo')).toHaveLength(1)
  })

  test('a drop on the thumbnail strip inserts at the indicated position', async () => {
    mockCore()
    await editTextMode()
    thumb(1).getBoundingClientRect = () => new DOMRect(0, 0, 160, 200)
    document.elementFromPoint = () => thumb(1)
    await dropFiles(['/d/a.pdf'], 40, 30) // upper half of the first thumbnail: before page 1
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(5))
    expect(inserts()).toEqual([{ at: 0, source: '/d/a.pdf' }])
    expect(selectedPages()).toEqual([1, 2, 3])
  })

  test('a multi-file drop inserts in order as separate undo steps', async () => {
    mockCore()
    await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(7))
    expect(inserts()).toEqual([{ at: 2, source: '/d/a.pdf' }, { at: 5, source: '/d/b.pdf' }])
    expect(selectedPages()).toEqual([3, 4, 5, 6, 7])
  })

  // Covers the in-flight counter while a file is pending (Undo is refused then); it does not
  // prove the hold BETWEEN two files, which no mock can observe (the batch-wide hold in tryInsert is a kept safeguard).
  test('a multi-file drop refuses Undo while a file insert is in flight (in-flight counter only)', async () => {
    let release!: () => void
    mockCore()
    const inner = vi.mocked(invoke).getMockImplementation()!
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'insert_pages_from_file' && (args as { source: string }).source === '/d/b.pdf') {
        await new Promise<void>((r) => { release = r })
      }
      return inner(command, args)
    })
    const user = await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    // a.pdf is in and b.pdf is pending: Undo (enabled by the first insert) does nothing in between.
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(5))
    expect(release).toBeTypeOf('function')
    await user.click(screen.getByRole('button', { name: 'Undo' }))
    expect(calls('undo')).toEqual([])
    await act(async () => release())
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(7))
    expect(calls('undo')).toEqual([])
  })

  test('a protected file mid-batch prompts, then continues with the rest', async () => {
    mockCore()
    const user = await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf', '/d/enc.pdf', '/d/b.pdf'])
    const dialog = await screen.findByRole('dialog', { name: 'Password required' })
    expect(within(dialog).getByText('To insert pages from enc.pdf, enter its password.')).toBeInTheDocument()
    expect(inserts()).toEqual([{ at: 2, source: '/d/a.pdf' }, { at: 5, source: '/d/enc.pdf' }])
    await user.type(within(dialog).getByLabelText('Password'), 'secret')
    await user.click(within(dialog).getByRole('button', { name: 'Insert' }))
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(10))
    expect(inserts().slice(2)).toEqual([{ at: 5, source: '/d/enc.pdf', password: 'secret' }, { at: 8, source: '/d/b.pdf' }])
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  test('cancelling the prompt reports the files left out', async () => {
    mockCore()
    const user = await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf', '/d/enc.pdf', '/d/b.pdf'])
    const dialog = await screen.findByRole('dialog', { name: 'Password required' })
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }))
    expect(screen.getByText('Not inserted: b.pdf.')).toBeInTheDocument()
    expect(inserts().map((c) => c.source)).toEqual(['/d/a.pdf', '/d/enc.pdf'])
    expect(within(strip()).getAllByRole('option')).toHaveLength(5)
  })

  test('a file that fails is named in the banner and the others are still inserted', async () => {
    mockCore()
    await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/bad.pdf', '/d/b.pdf'])
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(4))
    expect(screen.getByText('bad.pdf: This file is not a valid PDF or is damaged.')).toBeInTheDocument()
    expect(inserts()).toEqual([{ at: 2, source: '/d/bad.pdf' }, { at: 2, source: '/d/b.pdf' }])
    expect(selectedPages()).toEqual([3, 4])
  })

  // Covers the in-flight counter while a file is pending; it does not prove the hold BETWEEN files.
  test('closing while a drop insert is in flight is held (in-flight counter only)', async () => {
    let release!: () => void
    mockCore()
    const inner = vi.mocked(invoke).getMockImplementation()!
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'insert_pages_from_file') await new Promise<void>((r) => { release = r })
      if (command === 'quit_cancelled') return null
      return inner(command, args)
    })
    await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    await waitFor(() => expect(release).toBeTypeOf('function'))
    const held = vi.fn()
    await act(() => win.closeHandler?.({ preventDefault: held }))
    expect(held).toHaveBeenCalled()
    expect(screen.getByText('An edit is still being applied — try again in a moment.')).toBeInTheDocument()
    expect(confirm).not.toHaveBeenCalled()
    await act(async () => release())
    await waitFor(() => expect(calls('insert_pages_from_file')).toHaveLength(2))
    await act(async () => release())
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(7))
  })

  test('several failed files are listed on separate lines of one banner', async () => {
    mockCore()
    await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/bad.pdf', '/d/worse.pdf', '/d/b.pdf'])
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(4))
    const banner = screen.getByText(/bad\.pdf:/)
    expect(banner.textContent).toBe(
      'bad.pdf: This file is not a valid PDF or is damaged.\nworse.pdf: This file is not a valid PDF or is damaged.',
    )
  })

  /** Holds the insert of '/d/b.pdf' until `release` is called; get_text_blocks returns one editable block. */
  function holdSecondFile() {
    const hold = { release: undefined as undefined | (() => void) }
    const block: TextBlock = {
      id: 0, page: 0, revision: 0, rect: { x: 30, y: 60, w: 120, h: 15 },
      confidence: 1, editable: true, reasons: [], lineHeightPt: 14.4,
      content: { paragraphs: [{
        align: 'left', kind: { type: 'plain' }, runs: [{
          text: 'Edit this', style: { family: 'Helvetica', cssFamily: 'Helvetica, sans-serif',
            sizePt: 12, bold: false, italic: false, underline: false, color: '#000000' },
        }],
      }] },
    }
    mockCore({ get_text_blocks: () => [{ ...block, revision: current.revision }] })
    const inner = vi.mocked(invoke).getMockImplementation()!
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'insert_pages_from_file' && (args as { source: string }).source === '/d/b.pdf') {
        await new Promise<void>((r) => { hold.release = r })
      }
      return inner(command, args)
    })
    return hold
  }

  test('a text block cannot be opened while a drop insert batch is in flight', async () => {
    const hold = holdSecondFile()
    const user = await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(5))
    expect(hold.release).toBeTypeOf('function')
    await user.click(await screen.findByRole('button', { name: 'Edit this' }))
    expect(screen.queryByRole('textbox', { name: 'Edit PDF text' })).toBeNull()
    await act(async () => hold.release!())
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(7))
    expect(screen.queryByText('The page changed since this block was opened.', { exact: false })).toBeNull()
    // Once the batch is done the block opens as usual.
    await user.click(await screen.findByRole('button', { name: 'Edit this' }))
    expect(await screen.findByRole('textbox', { name: 'Edit PDF text' })).toBeInTheDocument()
  })

  test('a text box cannot be drawn while a drop insert batch is in flight', async () => {
    const hold = holdSecondFile()
    const user = await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(5))
    await user.click(screen.getByRole('button', { name: 'Text Box' }))
    const layer = screen.getAllByLabelText('Draw a text box')[0]
    const down = new MouseEvent('pointerdown', { bubbles: true, button: 0, clientX: 50, clientY: 50 })
    const up = new MouseEvent('pointerup', { bubbles: true, button: 0, clientX: 250, clientY: 90 })
    Object.defineProperty(down, 'pointerId', { value: 1 })
    Object.defineProperty(up, 'pointerId', { value: 1 })
    fireEvent(layer, down)
    fireEvent(layer, up)
    expect(screen.queryByRole('textbox', { name: 'Edit PDF text' })).toBeNull()
    expect(screen.getByText('An edit is still being applied — try again in a moment.')).toBeInTheDocument()
    await act(async () => hold.release!())
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(7))
  })

  test('Open is refused while a drop insert batch is in flight', async () => {
    const hold = holdSecondFile()
    const user = await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(5))
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'File' }))
    await user.click(screen.getByRole('button', { name: 'Open' }))
    expect(screen.getByText('An edit is still being applied — try again in a moment.')).toBeInTheDocument()
    expect(calls('choose_open_path')).toHaveLength(1) // only the open in editTextMode
    await act(async () => hold.release!())
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(7))
    expect(selectedPages()).toEqual([3, 4, 5, 6, 7])
  })

  test('Cmd+O is refused while a drop insert batch is in flight', async () => {
    const hold = holdSecondFile()
    await editTextMode()
    document.elementFromPoint = () => document.body
    await dropFiles(['/d/a.pdf', '/d/b.pdf'])
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(5))
    fireEvent.keyDown(window, { key: 'o', metaKey: true })
    await waitFor(() => expect(screen.getByText('An edit is still being applied — try again in a moment.')).toBeInTheDocument())
    expect(calls('choose_open_path')).toHaveLength(1)
    expect(calls('open_document')).toHaveLength(1)
    await act(async () => hold.release!())
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(7))
  })

  test('Insert from File… still inserts a single file', async () => {
    let picked = false
    mockCore({ choose_open_path: () => (picked ? '/d/b.pdf' : ((picked = true), base.path)) })
    render(<App />)
    const user = userEvent.setup()
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('two.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' })) // page edits need Editing mode
    await user.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'Pages' }))
    await user.click(screen.getByRole('button', { name: 'Insert from File…' }))
    await waitFor(() => expect(within(strip()).getAllByRole('option')).toHaveLength(4))
    expect(inserts()).toEqual([{ at: 1, source: '/d/b.pdf' }])
    expect(selectedPages()).toEqual([2, 3])
  })
})

describe('Compress', () => {
  const original: DocInfo = {
    id: 21, path: '/x/Form.pdf', title: 'Form.pdf', encrypted: false, revision: 3,
    dirty: true, canUndo: true, canRedo: false,
    pages: [0, 1, 2].map((index) => ({ index, widthPt: 612, heightPt: 792, rotationDeg: 0 })),
  }
  const destination = '/x/Form (compressed).pdf'
  const result: CompressPreview = {
    preview: { ...original, id: 22, path: null, revision: 0, dirty: false, canUndo: false },
    sourceRevision: 3, origin: 'unsavedEdits', target: 6000, targetMet: true,
    report: {
      bytesBefore: 12000, bytesAfter: 5000, steps: [],
      images: { total: 1, recompressed: 1, kept: 0, skipped: [] },
      settings: {
        imageDpi: 150, jpegQuality: 62, stripMetadata: true, removeUnused: true, recompressStreams: true,
      },
    },
  }
  const selectTool = (name: string) =>
    fireEvent.click(within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name }))
  const save = () => screen.getByRole('button', { name: 'Save compressed copy…' })
  const calls = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name)

  beforeEach(() => {
    vi.useFakeTimers()
    vi.stubGlobal('__TAURI_INTERNALS__', { transformCallback: () => 1 })
  })
  afterEach(() => vi.useRealTimers())

  async function setup(doc = original, run: (args: unknown) => Promise<CompressPreview> = async () => result) {
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      switch (command) {
        case 'choose_open_path': return doc.path
        case 'open_document': return doc
        case 'get_outline': return []
        case 'choose_save_path': return destination
        case 'search_document': return [{ page: 2, rects: [] }, { page: 1, rects: [] }]
        case 'document_info': return doc
        case 'save_document': return { path: doc.path, backup: null, encryptionDropped: false }
        case 'save_compressed_copy': return { path: destination, backup: null, encryptionDropped: doc.encrypted }
        case 'close_document':
        case 'cancel_compress':
        case 'close_compress_preview': return undefined
        case 'compress_preview': return run(args)
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
    render(<App />)
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Open' })))
    expect(screen.getByTitle(doc.title)).toBeInTheDocument()
    selectTool('Compress')
  }

  test('Compress tab shows the compare view and runs a preview', async () => {
    await setup()
    expect(screen.getByRole('heading', { name: 'Original' })).toBeVisible()
    expect(screen.getByRole('heading', { name: 'Compressed' })).toBeVisible()
    await act(async () => vi.advanceTimersByTimeAsync(499))
    expect(calls('compress_preview')).toHaveLength(0)
    await act(async () => vi.advanceTimersByTimeAsync(1))
    expect(calls('compress_preview')).toEqual([['compress_preview', {
      doc: 21, target: { kind: 'percent', value: 50 }, onProgress: expect.anything(),
    }]])
  })

  test('save compressed copy uses the suggested name and keeps the document', async () => {
    await setup()
    await act(async () => vi.advanceTimersByTimeAsync(500))
    await act(async () => fireEvent.click(save()))
    expect(calls('choose_save_path')).toEqual([['choose_save_path', { defaultPath: destination }]])
    expect(calls('save_compressed_copy')).toEqual([['save_compressed_copy', { doc: 21, preview: 22, dest: destination }]])
    expect(calls('document_info')).toHaveLength(0)
    expect(screen.getByTitle('Form.pdf')).toBeInTheDocument()
    expect(screen.getByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument()
    expect(screen.getByText('Compressed copy saved as Form (compressed).pdf.')).toBeInTheDocument()
  })


  test('a smaller copy over the limit can still be saved from its own preview', async () => {
    const missed = {
      ...result, target: 5242880, targetMet: false,
      report: { ...result.report, bytesBefore: 8000000, bytesAfter: 7000000 },
    }
    const smaller = {
      ...missed, preview: { ...result.preview, id: 23 }, rasterizedPages: [0],
      report: { ...missed.report, bytesAfter: 5300000 },
    }
    await setup(original, async (args) => (args as { smallerCopy?: boolean }).smallerCopy ? smaller : missed)
    await act(async () => vi.advanceTimersByTimeAsync(500))
    expect(screen.queryByRole('button', { name: 'Try smaller copy' })).toBeNull()
    fireEvent.click(screen.getByRole('radio', { name: 'No bigger than' }))
    await act(async () => vi.advanceTimersByTimeAsync(500))
    expect(calls('compress_preview')).toHaveLength(2)
    expect(save()).toBeEnabled()

    fireEvent.click(screen.getByRole('button', { name: 'Try smaller copy' }))
    expect(save()).toBeDisabled()
    await act(async () => vi.advanceTimersByTimeAsync(500))
    expect(screen.getByRole('status')).toHaveTextContent(/Upload limit missed.*5,300,000 bytes/)
    expect(screen.getByRole('status')).toHaveTextContent(/Pages converted to images.*1/)
    expect(screen.getByRole('button', { name: 'Use normal compression' })).toBeEnabled()
    expect(save()).toBeEnabled()
    await act(async () => fireEvent.click(save()))
    expect(calls('save_compressed_copy')).toEqual([['save_compressed_copy', { doc: 21, preview: 23, dest: destination }]])
  })

  test('changing the target while the save dialog is pending invalidates the chosen copy', async () => {
    await setup()
    await act(async () => vi.advanceTimersByTimeAsync(500))
    let chooseDestination: ((value: string) => void) | undefined
    const invokeFixture = vi.mocked(invoke).getMockImplementation()
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'choose_save_path') return new Promise((resolve) => { chooseDestination = resolve })
      return invokeFixture?.(command, args)
    })
    await act(async () => fireEvent.click(save()))
    expect(chooseDestination).toBeTypeOf('function')
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Reduction percentage' }), { target: { value: '60' } })
    await act(async () => chooseDestination?.(destination))
    expect(calls('save_compressed_copy')).toHaveLength(0)
  })

  test('saving a clean source refreshes its preview', async () => {
    await setup({ ...original, dirty: false })
    await act(async () => vi.advanceTimersByTimeAsync(500))
    expect(save()).toBeEnabled()
    await act(async () => fireEvent.keyDown(window, { key: 's', metaKey: true }))
    expect(calls('save_document')).toEqual([['save_document', { doc: 21 }]])
    expect(save()).toBeDisabled()
    await act(async () => vi.advanceTimersByTimeAsync(500))
    expect(calls('compress_preview')).toHaveLength(2)
    expect(save()).toBeEnabled()
  })

  test('a stale preview during save refreshes the comparison', async () => {
    await setup()
    await act(async () => vi.advanceTimersByTimeAsync(500))
    const invokeFixture = vi.mocked(invoke).getMockImplementation()
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'save_compressed_copy') throw { kind: 'Stale' }
      return invokeFixture?.(command, args)
    })
    await act(async () => fireEvent.click(save()))
    expect(save()).toBeDisabled()
    await act(async () => vi.advanceTimersByTimeAsync(500))
    expect(calls('compress_preview')).toHaveLength(2)
    expect(save()).toBeEnabled()
  })

  test('saving a copy of an encrypted document confirms first', async () => {
    vi.mocked(confirm).mockResolvedValue(false)
    await setup({ ...original, encrypted: true })
    await act(async () => vi.advanceTimersByTimeAsync(500))
    await act(async () => fireEvent.click(save()))
    expect(confirm).toHaveBeenCalledExactlyOnceWith('The saved copy may not keep its password protection. Continue?')
    expect(calls('choose_save_path')).toHaveLength(0)
    expect(calls('save_compressed_copy')).toHaveLength(0)
  })

  test('leaving the Compress tab closes the preview', async () => {
    await setup()
    await act(async () => vi.advanceTimersByTimeAsync(500))
    await act(async () => selectTool('Edit'))
    expect(calls('close_compress_preview')).toEqual([['close_compress_preview', { doc: 21 }]])
  })

  test('a preview failure is shown in the app banner', async () => {
    await setup(original, () => Promise.reject({ kind: 'InvalidRequest', message: "This protected PDF can't be compressed." }))
    await act(async () => vi.advanceTimersByTimeAsync(500))
    const banner = screen.getByRole('button', { name: 'Dismiss' }).parentElement
    expect(banner).toHaveTextContent("The request was not valid: This protected PDF can't be compressed.")
  })

  test('search navigates the comparison to the active match', async () => {
    await setup()
    const picker = within(screen.getByRole('navigation', { name: 'Compare pages' }))
    const search = screen.getByRole('searchbox', { name: 'Search' })
    fireEvent.change(search, { target: { value: 'quarterly' } })
    await act(async () => fireEvent.keyDown(search, { key: 'Enter' }))
    expect(picker.getByText('3 / 3')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: 'Next match' }))
    expect(picker.getByText('2 / 3')).toBeInTheDocument()
  })

  test('a search started on Edit resolves to the active comparison tab', async () => {
    await setup()
    selectTool('Edit')
    let finishSearch: ((hits: SearchHit[]) => void) | undefined
    const invokeFixture = vi.mocked(invoke).getMockImplementation()
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'search_document') return new Promise((resolve) => { finishSearch = resolve })
      return invokeFixture?.(command, args)
    })
    const search = screen.getByRole('searchbox', { name: 'Search' })
    fireEvent.change(search, { target: { value: 'quarterly' } })
    fireEvent.keyDown(search, { key: 'Enter' })
    selectTool('Compress')
    expect(finishSearch).toBeTypeOf('function')
    await act(async () => finishSearch?.([{ page: 2, rects: [] }]))
    const picker = within(screen.getByRole('navigation', { name: 'Compare pages' }))
    expect(picker.getByText('3 / 3')).toBeInTheDocument()
  })

  test('closing the document while a run is in flight shows no banner', async () => {
    let rejectRun: ((error: unknown) => void) | undefined
    await setup({ ...original, dirty: false }, () => new Promise((_, reject) => { rejectRun = reject }))
    await act(async () => vi.advanceTimersByTimeAsync(500))
    expect(rejectRun).toBeTypeOf('function')
    const preventDefault = vi.fn()
    await act(async () => {
      await win.closeHandler?.({ preventDefault })
      rejectRun?.({ kind: 'Cancelled' })
    })
    expect(preventDefault).not.toHaveBeenCalled()
    expect(screen.queryByRole('button', { name: 'Dismiss' })).not.toBeInTheDocument()
  })
})

describe('signing documents', () => {
  const doc: DocInfo = {
    id: 25, path: '/test/contract.pdf', title: 'contract.pdf', encrypted: false, revision: 0,
    dirty: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  const output = { ...doc, id: 26, path: '/test/contract (signed).pdf', title: 'contract (signed).pdf' }
  const signed = { kind: 'signed', signatures: [
    { signer: 'Taylor Reed', signedAt: '2026-11-20T10:15:00Z', status: 'valid', coversWholeFile: true },
  ] }

  function mockSigning(initial = doc, originallySigned = false) {
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      const params = args as Record<string, unknown>
      switch (command) {
        case 'choose_open_path': return doc.path
        case 'open_document': return params.path === output.path ? output : initial
        case 'document_info': return initial
        case 'get_outline':
        case 'get_text_blocks':
        case 'get_text_tables':
        case 'list_font_families': return []
        case 'get_signature_state': return originallySigned || params.doc === output.id ? signed : { kind: 'none' }
        case 'choose_certificate_path': return '/test/identity.p12'
        case 'choose_save_path': return params.defaultPath
        case 'list_signatures': return { warnings: [], signatures: [
          { id: 'test-stamp', name: 'Taylor', kind: 'typed', widthPx: 300, heightPx: 100, png: [1, 2, 3] },
        ] }
        case 'sign_with_certificate': return output.path
        case 'place_signature': return { info: { ...initial, revision: 1, dirty: true, canUndo: true }, notices: [] }
        case 'get_signature_stamps': return []
        case 'undo': return { ...initial, revision: 2, canRedo: true }
        case 'close_document': return undefined
        default: throw new Error(`Unexpected command: ${command}`)
      }
    })
  }

  test('signs a separate copy and opens it in Viewing', async () => {
    mockSigning()
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    const sign = await screen.findByRole('button', { name: 'Sign with certificate…' })
    await waitFor(() => expect(sign).toBeEnabled())
    await user.click(sign)
    await user.click(screen.getByRole('button', { name: 'Choose certificate…' }))
    await user.type(screen.getByLabelText('Certificate password'), 'test secret')
    await user.click(screen.getByRole('button', { name: 'Sign and save copy' }))
    expect(await screen.findByText('Signed by Taylor Reed · Valid')).toBeInTheDocument()
    expect(screen.getByRole('radio', { name: 'Viewing' })).toBeChecked()
    expect(screen.getByRole('button', { name: 'Undo' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Sign with certificate…' })).toBeDisabled()
    expect(invoke).toHaveBeenCalledWith('choose_save_path', { defaultPath: output.path })
    expect(invoke).toHaveBeenCalledWith('sign_with_certificate', {
      doc: doc.id, revision: 0, certificate: '/test/identity.p12', password: 'test secret',
      dest: output.path, appearance: null,
    })
    expect(screen.queryByLabelText('Certificate password')).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Signatures' }))
    expect(screen.getByRole('dialog', { name: 'Document signatures' })).toHaveTextContent('Taylor Reed')
  })

  test('checks once before editing a signed PDF and defaults an edited save to a copy', async () => {
    mockSigning({ ...doc, dirty: true }, true)
    vi.mocked(confirm).mockResolvedValueOnce(false).mockResolvedValueOnce(true)
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByText('Saved PDF · Signed by Taylor Reed · Valid')
    const editing = screen.getByRole('radio', { name: 'Editing' })
    const viewing = screen.getByRole('radio', { name: 'Viewing' })
    await user.click(editing)
    expect(viewing).toBeChecked()
    await user.click(editing)
    expect(editing).toBeChecked()
    await user.click(viewing)
    await user.click(editing)
    expect(editing).toBeChecked()
    expect(confirm).toHaveBeenCalledTimes(2)
    await user.click(fileTab())
    await user.click(screen.getByRole('button', { name: 'Save' }))
    expect(invoke).toHaveBeenCalledWith('choose_save_path', { defaultPath: '/test/contract (edited).pdf' })
    expect(invoke).not.toHaveBeenCalledWith('save_document', expect.anything())
  })

  test('replacing a PDF clears the previous document’s search field', async () => {
    mockSigning()
    let openings = 0
    const base = vi.mocked(invoke).getMockImplementation()!
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'open_document' && ++openings > 1) return output
      if (command === 'search_document') return [{ page: 0, rects: [] }]
      return base(command, args)
    })
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle(doc.title)
    await user.type(screen.getByRole('searchbox', { name: 'Search' }), 'alpha{Enter}')
    expect(await screen.findByText('1 / 1')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await waitFor(() => expect(screen.getByRole('searchbox', { name: 'Search' })).toHaveValue(''))
    expect(screen.getByText('0 / 0')).toBeInTheDocument()
  })

  test('places a saved image in Editing and undoes the placement', async () => {
    mockSigning()
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await user.click(await screen.findByRole('tab', { name: 'Edit' }))
    expect(screen.getByRole('button', { name: 'Add signature' })).toBeDisabled()
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    const signature = screen.getByRole('button', { name: 'Add signature' })
    expect(screen.queryByRole('button', { name: 'Saved signatures' })).not.toBeInTheDocument()
    await user.click(signature)
    const menu = screen.getByRole('menu', { name: 'Signatures' })
    expect(within(menu).getByRole('menuitem', { name: 'Add new signature…' })).toBeVisible()
    await user.click(await within(menu).findByRole('menuitem', { name: 'Taylor' }))
    const placement = await screen.findByRole('button', { name: 'Place signature on this page' })
    expect(placement.tagName).toBe('BUTTON')
    placement.focus()
    await user.keyboard('{Enter}')
    expect(invoke).toHaveBeenCalledWith('place_signature', {
      doc: doc.id, page: 0, revision: 0, rect: { x: 36, y: 36, w: 150, h: 50 }, png: [1, 2, 3],
    })
    await screen.findByRole('group', { name: 'Signature handles' })
    await user.click(screen.getByRole('button', { name: 'Undo' }))
    await waitFor(() => expect(screen.queryByRole('group', { name: 'Signature handles' })).not.toBeInTheDocument())
  })

  test('the signature dropdown opens the creation dialog and restores focus on Escape', async () => {
    mockSigning()
    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await user.click(await screen.findByRole('radio', { name: 'Editing' }))
    const trigger = screen.getByRole('button', { name: 'Add signature' })
    await user.click(trigger)
    expect(trigger).toHaveAttribute('aria-expanded', 'true')
    await user.keyboard('{Escape}')
    expect(trigger).toHaveAttribute('aria-expanded', 'false')
    expect(trigger).toHaveFocus()
    await user.click(trigger)
    await user.click(screen.getByRole('menuitem', { name: 'Add new signature…' }))
    expect(await screen.findByRole('dialog', { name: 'Add signature' })).toBeVisible()
    expect(screen.queryByRole('menu', { name: 'Signatures' })).not.toBeInTheDocument()
  })
})

test('a form shows a banner in Viewing; Fill form enters Editing, shows the fields and a fill is sent once', async () => {
  const doc: DocInfo = {
    id: 8, path: '/test/form.pdf', title: 'form.pdf', encrypted: false, revision: 3, dirty: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  const widget = {
    field: 20, widget: 21, name: 'applicant', kind: 'text', rect: { x: 100, y: 100, w: 200, h: 20 },
    value: { kind: 'text', text: '' }, options: [], onState: null, readOnly: false, required: false, multiline: false,
    password: false, comb: false, maxLen: null, align: 0, multiSelect: false, editable: false, tab: 0,
  }
  vi.mocked(invoke).mockImplementation(async (command) => {
    switch (command) {
      case 'choose_open_path': return doc.path
      case 'open_document': return doc
      case 'get_outline': return []
      case 'get_signature_state': return { kind: 'none' }
      case 'form_info': return { fields: 1, widgets: 1, xfa: false, hasSignatureFields: false }
      case 'list_form_fields': return [widget]
      case 'get_text_blocks': return []
      case 'get_text_tables': return []
      case 'set_field_value': return { ...doc, revision: 4, dirty: true, canUndo: true }
      default: throw new Error(`Unexpected command: ${command}`)
    }
  })
  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('form.pdf')
  expect(await screen.findByText(/This form has 1 field/)).toBeInTheDocument()
  await user.click(screen.getByRole('button', { name: 'Fill form' }))
  const box = await screen.findByRole('textbox', { name: 'applicant' })
  await user.type(box, 'Anna{Enter}')
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('set_field_value', {
    doc: 8, page: 0, revision: 3, patch: { field: 20, value: { kind: 'text', text: 'Anna' } },
  }))
  expect(vi.mocked(invoke).mock.calls.filter(([c]) => c === 'set_field_value')).toHaveLength(1)
})

test('placing an image switches from markup to image move and resize handles', async () => {
  const doc: DocInfo = {
    id: 9, path: '/test/pics.pdf', title: 'pics.pdf', encrypted: false, revision: 1, dirty: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  const image = { id: 'abcdef0123456789', page: 0, rect: { x: 100, y: 120, w: 204, h: 102 }, rotation: 0 }
  vi.stubGlobal('PointerEvent', MouseEvent)
  vi.stubGlobal('createImageBitmap', vi.fn(async () => ({ width: 200, height: 100, close: vi.fn() })))
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    switch (command) {
      case 'choose_open_path': return doc.path
      case 'open_document': return doc
      case 'get_outline': return []
      case 'get_signature_state': return { kind: 'none' }
      case 'form_info': return { fields: 0, widgets: 0, xfa: false, hasSignatureFields: false }
      case 'get_text_blocks': return []
      case 'get_text_tables': return []
      case 'list_annotations': return []
      case 'list_page_images': return (args as { revision: number }).revision > 1 ? [image] : []
      case 'place_image': return { info: { ...doc, revision: 2, dirty: true }, notices: [] }
      case 'revise_image': return { ...doc, revision: 3, dirty: true }
      default: throw new Error(`Unexpected command: ${command}`)
    }
  })
  const user = userEvent.setup()
  const { container } = render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('pics.pdf')
  await user.click(screen.getByRole('radio', { name: 'Editing' }))
  await user.click(await screen.findByRole('button', { name: 'Highlight text' }))
  expect(screen.getByRole('button', { name: 'Highlight text' })).toHaveAttribute('aria-pressed', 'true')
  const input = container.querySelector('input[type="file"]') as HTMLInputElement
  await user.upload(input, new File([new Uint8Array([137, 80, 78, 71])], 'a.png', { type: 'image/png' }))
  await waitFor(() => expect(container.querySelector('.image-placement')).not.toBeNull())
  expect(screen.getByRole('button', { name: 'Highlight text' })).toHaveAttribute('aria-pressed', 'false')
  const surface = container.querySelector('.image-placement')!
  fireEvent.pointerDown(surface, { button: 0, pointerId: 1, clientX: 100, clientY: 120 })
  fireEvent.pointerUp(surface, { pointerId: 1, clientX: 100, clientY: 120 })
  const handles = await screen.findByRole('group', { name: 'Image handles' })
  const move = within(handles).getByRole('separator', { name: 'Move image' })
  expect(within(handles).getByRole('separator', { name: 'Resize width (right)' })).toBeVisible()
  fireEvent.keyDown(move, { key: 'ArrowRight' })
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('revise_image', expect.objectContaining({
    doc: 9, page: 0, revision: 2, id: image.id, rect: { ...image.rect, x: 101 },
  })))
  const refreshed = await screen.findByRole('group', { name: 'Image handles' })
  fireEvent.keyDown(within(refreshed).getByRole('separator', { name: 'Resize width (right)' }), { key: 'ArrowRight' })
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('revise_image', expect.objectContaining({
    revision: 3, id: image.id, rect: expect.objectContaining({ w: 205, h: 102.5 }),
  })))
  vi.unstubAllGlobals()
})

test('Make searchable follows signed-document consent and starts only on request', async () => {
  const scan: DocInfo = {
    id: 60, path: '/test/scan.pdf', title: 'scan.pdf', encrypted: false,
    revision: 0, dirty: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  vi.stubGlobal('__TAURI_INTERNALS__', { transformCallback: () => 123 })
  vi.mocked(confirm).mockResolvedValueOnce(false).mockResolvedValueOnce(true)
  vi.mocked(invoke).mockImplementation(async (command) => {
    switch (command) {
      case 'choose_open_path': return scan.path
      case 'open_document': return scan
      case 'get_signature_state': return { kind: 'signed', signatures: [
        { signer: 'Reader', status: 'valid', coversWholeFile: true },
      ] }
      case 'ocr_pages': return { pages: [{ page: 0, eligible: true }] }
      case 'ocr_languages': return ['en-US', 'ru-RU', 'uk-UA']
      case 'prepare_searchable': return { preparationId: 'test', recognizedPages: 1, skippedPages: 0 }
      case 'commit_searchable': return { ...scan, revision: 1, canUndo: true, dirty: true }
      default: return []
    }
  })
  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('scan.pdf')
  await user.click(screen.getByRole('radio', { name: 'Editing' }))
  expect(screen.getByRole('radio', { name: 'Viewing' })).toBeChecked()
  expect(invoke).not.toHaveBeenCalledWith('ocr_pages', expect.anything())
  expect(screen.queryByRole('region', { name: 'Scanned page' })).not.toBeInTheDocument()
  await user.click(screen.getByRole('radio', { name: 'Editing' }))
  const suggestion = await screen.findByRole('region', { name: 'Scanned page' })
  await user.click(within(suggestion).getByRole('button', { name: 'Make searchable…' }))
  expect(await screen.findByText(/Made 1 page searchable/)).toBeInTheDocument()
  expect(invoke).toHaveBeenCalledWith('prepare_searchable', expect.objectContaining({ pages: [0], languages: [] }))
  expect(invoke).toHaveBeenCalledWith('commit_searchable', { preparationId: 'test' })
})

test('File closes the document and keeps the window open after discard consent', async () => {
  const doc: DocInfo = {
    id: 81, path: '/test/close.pdf', title: 'close.pdf', encrypted: false, revision: 1,
    dirty: true, canUndo: true, canRedo: false, pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  vi.mocked(confirm).mockResolvedValueOnce(false).mockResolvedValueOnce(true)
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === 'choose_open_path') return doc.path
    if (command === 'open_document') return doc
    return []
  })
  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('close.pdf')
  const close = screen.getByRole('button', { name: 'Close document' })
  await user.click(close)
  expect(invoke).not.toHaveBeenCalledWith('close_document', expect.anything())
  await user.click(close)
  await screen.findByText(/Open a PDF/)
  expect(invoke).toHaveBeenCalledWith('close_document', { doc: 81 })
  expect(screen.getByRole('button', { name: 'Open' })).toBeEnabled()
  expect(screen.getByRole('button', { name: 'Close document' })).toBeDisabled()
})

test('scanned text opens the shared editor on sampled paper and Cancel releases its preparation', async () => {
  const scan: DocInfo = {
    id: 61, path: '/test/tinted.pdf', title: 'tinted.pdf', encrypted: false,
    revision: 2, dirty: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  const rect = { x: 25, y: 30, w: 120, h: 18 }
  const line = { id: 7, text: 'Recognized line', rect, frame: rect, paper: [225, 210, 190], sizePt: 12, reason: null }
  vi.stubGlobal('__TAURI_INTERNALS__', { transformCallback: () => 123 })
  vi.mocked(invoke).mockImplementation(async (command) => {
    switch (command) {
      case 'choose_open_path': return scan.path
      case 'open_document': return scan
      case 'get_signature_state': return { kind: 'none' }
      case 'ocr_pages': return { pages: [{ page: 0, eligible: true }] }
      case 'scan_edit_pages': return { pages: [{ page: 0, eligible: true }] }
      case 'ocr_languages': return ['en-US']
      case 'prepare_scan_edit': return { preparationId: 'p61', lines: [line, {
        ...line, id: 8, text: 'Uneven line', rect: { ...rect, y: 55 }, paper: null, reason: 'Uneven paper',
      }] }
      default: return []
    }
  })
  const user = userEvent.setup()
  const { container } = render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('tinted.pdf')
  await user.click(screen.getByRole('radio', { name: 'Editing' }))
  const targets = await screen.findByRole('group', { name: 'Recognized scan lines' })
  expect(invoke).not.toHaveBeenCalledWith('prepare_searchable', expect.anything())
  const readOnlyLine = within(targets).getByRole('button', { name: 'Uneven line' })
  expect(readOnlyLine).toHaveAccessibleDescription('Uneven paper')
  await user.click(readOnlyLine)
  expect(screen.getByText('Uneven paper')).toBeVisible()
  await user.click(within(targets).getByRole('button', { name: 'Recognized line' }))
  expect(container.querySelector('.tiptap')).toHaveTextContent('Recognized line')
  expect(container.querySelector<HTMLElement>('.ocr-scan-patch')?.style.backgroundColor).toBe('rgb(225, 210, 190)')
  expect(screen.queryByRole('group', { name: 'Recognized scan lines' })).not.toBeInTheDocument()
  fireEvent.pointerDown(document.body)
  expect(container.querySelector('.tiptap')).toHaveTextContent('Recognized line')
  await user.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(container.querySelector('.ocr-scan-patch')).toBeNull()
  expect(invoke).toHaveBeenCalledWith('cancel_searchable', { doc: scan.id })
  expect(invoke).not.toHaveBeenCalledWith('commit_scan_edit', expect.anything())
})

test('File conversion exports a DOCX and applies the edited Markdown to the chosen pages', async () => {
  const source: DocInfo = {
    id: 72, path: '/test/source.pdf', title: 'source.pdf', encrypted: false,
    revision: 0, dirty: false, canUndo: false, canRedo: false,
    pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  }
  vi.mocked(confirm).mockResolvedValue(true)
  vi.mocked(invoke).mockImplementation(async (command) => {
    switch (command) {
      case 'choose_open_path': return source.path
      case 'open_document': return source
      case 'get_signature_state': return { kind: 'unsigned' }
      case 'choose_conversion_path': return '/test/source.docx'
      case 'prepare_markdown': return '# Original'
      case 'rebuild_markdown': return { ...source, revision: 1, dirty: true, canUndo: true }
      default: return []
    }
  })
  const user = userEvent.setup()
  render(<App />)
  await user.click(screen.getByRole('button', { name: 'Open' }))
  await screen.findByTitle('source.pdf')
  await user.click(screen.getByRole('button', { name: 'Convert document…' }))
  const dialog = screen.getByRole('dialog', { name: 'Convert document' })
  await user.click(within(dialog).getByRole('button', { name: 'Export DOCX…' }))
  await within(dialog).findByText('DOCX exported.')
  expect(invoke).toHaveBeenCalledWith('choose_conversion_path', { format: 'docx', defaultPath: 'source.docx' })
  expect(invoke).toHaveBeenCalledWith('export_conversion', {
    doc: 72, revision: 0, pages: [0], format: 'docx', dest: '/test/source.docx',
  })
  await user.click(within(dialog).getByRole('button', { name: 'Edit Markdown' }))
  const draft = await within(dialog).findByRole('textbox', { name: 'Markdown' })
  await user.clear(draft)
  await user.type(draft, '# Revised')
  vi.mocked(confirm).mockResolvedValueOnce(false)
  await user.click(within(dialog).getByRole('button', { name: 'Close' }))
  expect(confirm).toHaveBeenCalledWith('Discard your unsaved Markdown changes?')
  expect(draft).toHaveValue('# Revised')
  await user.click(within(dialog).getByRole('button', { name: 'Replace pages…' }))
  await waitFor(() => expect(dialog).not.toBeInTheDocument())
  expect(invoke).toHaveBeenCalledWith('rebuild_markdown', {
    doc: 72, revision: 0, pages: [0], markdown: '# Revised', replace: true,
  })
})
