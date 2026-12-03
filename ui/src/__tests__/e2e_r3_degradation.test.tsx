import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { invoke } from '@tauri-apps/api/core'
import { afterEach, beforeEach, describe, expect, it, test, vi } from 'vitest'
import App from '../App'
import { prepareMarkdown } from '../api/ipc'
import { resetStartupForTests } from '../api/startup'
import type { CoreError, DocInfo, ScanEditLine, TextBlock } from '../api/types'
import ConversionDialog from '../conversion/ConversionDialog'
import { SearchablePanel } from '../ocr/SearchablePanel'
import { useScanEditing, type ScanEditSource } from '../ocr/useScanEditing'
import { useSearchable } from '../ocr/useSearchable'
import SettingsView from '../settings/SettingsView'
import { useTextEditing, type ApplyTextEdit } from '../textedit/useTextEditing'
import {
  createInvokeRouter,
  installDomViewportMocks,
  installPointerMocks,
  installTauriInternalsMock,
  makeDocInfo,
  makePages,
  parseTileOrThumbSrc,
  type InvokeHandler,
  type ViewportMockController,
} from './e2e_helpers'

vi.mock('@tauri-apps/api/core', async (importOriginal) => ({
  ...await importOriginal<typeof import('@tauri-apps/api/core')>(),
  invoke: vi.fn(),
}))
vi.mock('@tauri-apps/plugin-dialog', () => ({ confirm: vi.fn() }))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    label: 'main',
    onCloseRequested: async () => () => {},
    listen: async () => () => {},
  }),
}))

function isPostM5(): boolean {
  const nodeEnv = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env
  return nodeEnv?.E2E_POST_M5 === '1' || import.meta.env.E2E_POST_M5 === '1'
}

const VISION_UNAVAILABLE = {
  available: false,
  platformSupported: true,
  osSupported: false,
  computeSupported: false,
  reason: 'osUnsupported',
  detail: 'Apple Vision requires macOS 13 or newer.',
} as const

let viewport: ViewportMockController

beforeEach(() => {
  localStorage.clear()
  resetStartupForTests()
  vi.resetAllMocks()
  viewport = installDomViewportMocks({ width: 1200, height: 800, dpr: 1 })
  installTauriInternalsMock()
  installPointerMocks()
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  viewport.restore()
  vi.restoreAllMocks()
  vi.clearAllMocks()
})

function makeEditableBlock(overrides: Partial<TextBlock> = {}): TextBlock {
  return {
    id: 1,
    page: 0,
    revision: 1,
    rect: { x: 30, y: 60, w: 160, h: 18 },
    confidence: 1,
    editable: true,
    reasons: [],
    lineHeightPt: 14.4,
    content: {
      paragraphs: [{
        align: 'left',
        kind: { type: 'plain' },
        runs: [{
          text: 'Native paragraph',
          style: {
            family: 'Helvetica',
            cssFamily: 'Helvetica, sans-serif',
            sizePt: 12,
            bold: false,
            italic: false,
            underline: false,
            color: '#000000',
          },
        }],
      }],
    },
    ...overrides,
  }
}

function mockInvoke(handlers: Record<string, InvokeHandler>) {
  const router = createInvokeRouter(handlers)
  vi.mocked(invoke).mockImplementation(async (cmd, args) =>
    await router(cmd, (Array.isArray(args) ? undefined : args) as Record<string, unknown> | undefined),
  )
}

function mockAppInvoke(doc: DocInfo, overrides: Record<string, InvokeHandler> = {}) {
  mockInvoke({
    choose_open_path: () => doc.path,
    open_document: () => doc,
    close_document: () => undefined,
    get_outline: () => [],
    get_signature_state: () => ({ kind: 'none' }),
    list_signatures: () => ({ signatures: [], warnings: [] }),
    form_info: () => ({ fields: 0, widgets: 0, xfa: false, hasSignatureFields: false }),
    get_text_blocks: () => [],
    get_text_tables: () => [],
    list_font_families: () => ['Helvetica', 'Noto Sans'],
    list_page_images: () => [],
    list_annotations: () => [],
    get_signature_stamps: () => [],
    cancel_searchable: () => undefined,
    ocr_pages: () => ({ pages: [] }),
    scan_edit_pages: () => ({ pages: [] }),
    ...overrides,
  })
}

function invokeCalls(command: string) {
  return vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === command)
}

function makeDeferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

// ============================================================================
// Layer A — Baseline Active Tests (Tier 1: 6 tests, Tier 2: 6 tests)
// ============================================================================

describe('F16 Tier 1 — Frontend graceful degradation when Vision/OCR IPC fails', () => {
  test('F16-T1-1: SearchablePanel + useSearchable surfaces prepare_searchable error and keeps retry/close working', async () => {
    const coreError: CoreError = { kind: 'Pdfium', message: 'Apple Vision unavailable' }
    const applyEdit = vi.fn<ApplyTextEdit>(async (edit) => await edit())
    const onClose = vi.fn()

    mockInvoke({
      prepare_searchable: async () => {
        throw coreError
      },
      cancel_searchable: () => undefined,
    })

    function Harness() {
      const searchable = useSearchable({
        docId: 10,
        revision: 1,
        sourceVersion: 1,
        applyEdit,
      })
      return (
        <SearchablePanel
          pages={[0, 1]}
          currentPage={0}
          status={searchable.status}
          onStart={(pages) => void searchable.start(pages)}
          onCancel={searchable.cancel}
          onClose={onClose}
        />
      )
    }

    const user = userEvent.setup()
    render(<Harness />)

    const startBtn = screen.getByRole('button', { name: 'Make searchable' })
    await user.click(startBtn)

    const status = await screen.findByRole('status')
    expect(status).toHaveTextContent('The PDF engine reported a problem: Apple Vision unavailable')
    expect(startBtn).toBeEnabled()
    expect(screen.queryByRole('button', { name: 'Cancel' })).not.toBeInTheDocument()
    expect(invokeCalls('commit_searchable')).toHaveLength(0)
    expect(applyEdit).not.toHaveBeenCalled()

    await user.click(screen.getByRole('button', { name: 'Close' }))
    expect(onClose).toHaveBeenCalledTimes(1)
  })

  test('F16-T1-2: useScanEditing + SearchablePanel (editScan) surfaces prepare_scan_edit error and clears busy state', async () => {
    mockInvoke({
      prepare_scan_edit: async () => {
        throw new Error('Vision unsupported')
      },
      cancel_searchable: () => undefined,
    })

    const source: ScanEditSource = { doc: 11, revision: 2, page: 0, sourceVersion: 1 }
    let latestPrepared: unknown = 'unset'
    const onClose = vi.fn()

    function Harness() {
      const scan = useScanEditing(source)
      latestPrepared = scan.prepared
      return (
        <SearchablePanel
          editScan
          pages={[0]}
          currentPage={0}
          status={scan.status}
          onStart={() => void scan.start()}
          onCancel={scan.cancel}
          onClose={onClose}
        />
      )
    }

    const user = userEvent.setup()
    render(<Harness />)

    const recognizeBtn = screen.getByRole('button', { name: 'Recognize current page' })
    await user.click(recognizeBtn)

    const status = await screen.findByRole('status')
    expect(status).toHaveTextContent('Error: Vision unsupported')
    expect(latestPrepared).toBeUndefined()
    expect(recognizeBtn).toBeEnabled()
    expect(screen.queryByRole('button', { name: 'Cancel' })).not.toBeInTheDocument()
  })

  test('F16-T1-3: SettingsView handles mount probe failures and LaMa operation rejections cleanly', async () => {
    // 1) Mount probe failure
    mockInvoke({
      scan_model_installed: async () => {
        throw new Error('probe failed')
      },
      scan_model_enabled: async () => {
        throw new Error('probe failed')
      },
    })

    const user = userEvent.setup()
    render(<SettingsView />)

    expect(await screen.findByRole('alert')).toHaveTextContent('Could not check whether LaMa is installed.')
    expect(screen.getByRole('switch', { name: 'Use LaMa on uneven backgrounds' })).toBeDisabled()
    expect(screen.queryByRole('button', { name: 'Install Model' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Remove Model' })).not.toBeInTheDocument()

    // 2) Install operation rejection clears operation & leaves button interactive
    cleanup()
    mockInvoke({
      scan_model_installed: async () => false,
      scan_model_enabled: async () => false,
      install_scan_model: async () => {
        throw new Error('network error')
      },
    })

    render(<SettingsView />)
    const installBtn = await screen.findByRole('button', { name: 'Install Model' })
    await user.click(installBtn)
    expect(await screen.findByRole('alert')).toHaveTextContent('The model could not be updated.')
    expect(installBtn).toBeEnabled()

    // 3) Toggle operation rejection clears operation & leaves switch interactive
    cleanup()
    mockInvoke({
      scan_model_installed: async () => true,
      scan_model_enabled: async () => false,
      set_scan_model_enabled: async () => {
        throw new Error('write error')
      },
    })

    render(<SettingsView />)
    const toggle = await screen.findByRole('switch', { name: 'Use LaMa on uneven backgrounds' })
    await waitFor(() => expect(toggle).toBeEnabled())
    await user.click(toggle)
    expect(await screen.findByRole('alert')).toHaveTextContent('The setting could not be saved.')
    expect(toggle).toBeEnabled()
    expect(toggle).not.toBeChecked()
  })

  test('F16-T1-4: ConversionDialog displays CoreError from prepare_markdown, restores focus, and stays closable', async () => {
    const coreError: CoreError = { kind: 'Pdfium', message: 'OCR unavailable for scan page' }
    mockInvoke({
      prepare_markdown: async () => {
        throw coreError
      },
    })

    const onClose = vi.fn()
    const onSave = vi.fn(async () => true)
    const onRebuild = vi.fn(async () => true)

    const user = userEvent.setup()
    render(
      <ConversionDialog
        pageCount={2}
        currentPage={0}
        selected={[]}
        onLoad={(pages) => prepareMarkdown(42, 1, pages)}
        onSave={onSave}
        onRebuild={onRebuild}
        onClose={onClose}
      />,
    )

    const editMarkdownBtn = screen.getByRole('button', { name: 'Edit Markdown' })
    await user.click(editMarkdownBtn)

    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent('The PDF engine reported a problem: OCR unavailable for scan page')
    expect(screen.queryByText('Working…')).not.toBeInTheDocument()
    expect(editMarkdownBtn).toHaveFocus()
    expect(screen.getByRole('button', { name: 'Export DOCX…' })).toBeEnabled()

    const closeBtn = screen.getByRole('button', { name: 'Close' })
    expect(closeBtn).toBeEnabled()
    await user.keyboard('{Escape}')
    expect(onClose).toHaveBeenCalledTimes(1)
  })

  test('F16-T1-5: App keeps rendering, thumbnails, native text editing, save, and undo intact when OCR IPC rejects', async () => {
    const initialDoc = makeDocInfo({
      id: 21,
      path: '/test/mixed-degraded.pdf',
      title: 'mixed-degraded.pdf',
      revision: 1,
      pages: makePages(2),
    })
    const editedDoc: DocInfo = { ...initialDoc, revision: 2, dirty: true, canUndo: true }
    const undoneDoc: DocInfo = { ...initialDoc, revision: 3, dirty: false, canUndo: false, canRedo: true }
    const nativeBlock = makeEditableBlock({ id: 5, page: 0, revision: 1 })
    let currentDoc = initialDoc

    mockAppInvoke(initialDoc, {
      open_document: () => currentDoc,
      ocr_pages: async () => {
        throw { kind: 'Pdfium', message: 'Vision unavailable' }
      },
      scan_edit_pages: async () => {
        throw { kind: 'Pdfium', message: 'Vision unavailable' }
      },
      get_text_blocks: () => [nativeBlock],
      preview_text_layout: () => ({ rect: nativeBlock.rect, overlaps: [], exceedsPage: false, notices: [] }),
      edit_text_block: () => {
        currentDoc = editedDoc
        return { info: editedDoc, notices: [] }
      },
      save_document: () => ({ path: initialDoc.path, backup: null, encryptionDropped: false }),
      undo: () => {
        currentDoc = undoneDoc
        return undoneDoc
      },
    })

    const user = userEvent.setup()
    render(<App />)

    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('mixed-degraded.pdf')

    // PageView emits pdftile:// tile images and Thumbnails renders page options
    const pageView = screen.getByTestId('pageview')
    const tileImgs = within(pageView).getAllByRole('img')
    expect(tileImgs.length).toBeGreaterThan(0)
    for (const img of tileImgs) {
      const parsed = parseTileOrThumbSrc(img.getAttribute('src'))
      expect(parsed?.kind).toBe('tile')
    }
    const thumbStrip = screen.getByLabelText('Page thumbnails')
    expect(within(thumbStrip).getByRole('option', { name: 'Go to page 1' })).toBeInTheDocument()
    expect(within(thumbStrip).getByRole('option', { name: 'Go to page 2' })).toBeInTheDocument()

    // Enter Editing mode: OCR eligibility IPC rejects gracefully without banners or OCR tools
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await waitFor(() => expect(invokeCalls('ocr_pages')).toHaveLength(1))
    await waitFor(() => expect(invokeCalls('scan_edit_pages')).toHaveLength(1))

    expect(screen.queryByRole('region', { name: 'Scanned page' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Make searchable…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Edit scanned text…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    expect(invokeCalls('prepare_scan_edit')).toHaveLength(0)

    // Native text block editing works normally
    await user.click(await screen.findByRole('button', { name: 'Native paragraph' }))
    const editor = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    await user.type(editor, ' updated')
    await user.click(screen.getByRole('button', { name: 'Done' }))

    await waitFor(() => expect(invokeCalls('edit_text_block')).toHaveLength(1))
    expect(await screen.findByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument()

    // Save & Undo both succeed
    const fileTab = within(screen.getByRole('tablist', { name: 'Tools' })).getByRole('tab', { name: 'File' })
    await user.click(fileTab)
    await user.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(invokeCalls('save_document')).toHaveLength(1))

    const undoBtn = screen.getByRole('button', { name: 'Undo' })
    expect(undoBtn).toBeEnabled()
    await user.click(undoBtn)
    await waitFor(() => expect(invokeCalls('undo')).toHaveLength(1))
    await waitFor(() => expect(screen.getByRole('button', { name: 'Redo' })).toBeEnabled())
  })

  test('F16-T1-6: App falls back from invisibleText to canReplace when scan_edit_pages fails, while explaining complex invisible blocks', async () => {
    const doc = makeDocInfo({
      id: 22,
      path: '/test/ocr-fallback.pdf',
      title: 'ocr-fallback.pdf',
      revision: 1,
      pages: makePages(1),
    })
    const replaceableInvisible: TextBlock = makeEditableBlock({
      id: 10,
      editable: false,
      reasons: ['invisibleText'],
      replaceRect: { x: 30, y: 60, w: 180, h: 18 },
      scanPatch: { x: 30, y: 60, w: 180, h: 18 },
      content: {
        paragraphs: [{
          align: 'left',
          kind: { type: 'plain' },
          runs: [{
            text: 'Existing OCR line',
            style: {
              family: 'Helvetica',
              cssFamily: 'Helvetica, sans-serif',
              sizePt: 12,
              bold: false,
              italic: false,
              underline: false,
              color: '#000000',
            },
          }],
        }],
      },
    })
    const complexInvisible: TextBlock = makeEditableBlock({
      id: 11,
      editable: false,
      reasons: ['rotated', 'invisibleText'],
      rect: { x: 30, y: 120, w: 160, h: 18 },
      content: {
        paragraphs: [{
          align: 'left',
          kind: { type: 'plain' },
          runs: [{
            text: 'Sideways OCR line',
            style: {
              family: 'Helvetica',
              cssFamily: 'Helvetica, sans-serif',
              sizePt: 12,
              bold: false,
              italic: false,
              underline: false,
              color: '#000000',
            },
          }],
        }],
      },
    })

    let blocks = [replaceableInvisible, complexInvisible]
    mockAppInvoke(doc, {
      ocr_pages: async () => {
        throw new Error('Vision unavailable')
      },
      scan_edit_pages: async () => {
        throw new Error('Vision unavailable')
      },
      get_text_blocks: () => blocks,
      preview_text_box: () => ({ rect: replaceableInvisible.replaceRect!, overlaps: [], exceedsPage: false, notices: [] }),
      replace_unmapped_block: () => {
        blocks = [ { ...complexInvisible, revision: 2 } ]
        return { info: { ...doc, revision: 2, dirty: true, canUndo: true }, notices: [] }
      },
    })

    const user = userEvent.setup()
    render(<App />)

    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('ocr-fallback.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    // Complex rotated+invisibleText block explains why in-place editing is unavailable without calling OCR
    const complexBtn = await screen.findByRole('button', { name: 'Sideways OCR line' })
    await user.click(complexBtn)
    expect(screen.getByRole('status')).toHaveTextContent(
      'This block can’t be edited in place (rotated text, invisible OCR text).',
    )
    expect(invokeCalls('prepare_scan_edit')).toHaveLength(0)

    // Replaceable invisibleText block falls back cleanly to canReplace -> replace_unmapped_block
    await user.click(screen.getByRole('button', { name: 'Existing OCR line' }))
    const editor = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    await user.type(editor, ' revised')
    await user.click(screen.getByRole('button', { name: 'Done' }))

    await waitFor(() => expect(invokeCalls('replace_unmapped_block')).toHaveLength(1))
    expect(invokeCalls('prepare_scan_edit')).toHaveLength(0)
  })
})

describe('F16 Tier 2 — Edge cases, cancellation, retries, and post-failure recovery', () => {
  test('F16-T2-1: useSearchable handles commit_searchable rejection, Cancelled, and Stale without getting stuck', async () => {
    const applyEdit = vi.fn<ApplyTextEdit>(async (edit, onError) => {
      try {
        return await edit()
      } catch (err) {
        onError?.(err)
        return null
      }
    })

    let mode: 'commitFail' | 'cancelled' | 'stale' = 'commitFail'
    mockInvoke({
      prepare_searchable: async () => {
        if (mode === 'cancelled') throw { kind: 'Cancelled' } satisfies CoreError
        if (mode === 'stale') throw { kind: 'Stale' } satisfies CoreError
        return { preparationId: 'prep-fail', recognizedPages: 1, skippedPages: 0 }
      },
      commit_searchable: async () => {
        throw { kind: 'Pdfium', message: 'commit failed' } satisfies CoreError
      },
      cancel_searchable: () => undefined,
    })

    const { result } = renderHook(() =>
      useSearchable({ docId: 30, revision: 1, sourceVersion: 1, applyEdit }),
    )

    // (a) commit_searchable failure transitions out of committing into error
    await act(async () => {
      await result.current.start([0])
    })
    expect(result.current.status).toEqual({
      kind: 'error',
      message: 'The PDF engine reported a problem: commit failed',
    })

    // (b) Cancelled
    mode = 'cancelled'
    await act(async () => {
      await result.current.start([0])
    })
    expect(result.current.status).toEqual({ kind: 'cancelled' })

    // (c) Stale
    mode = 'stale'
    await act(async () => {
      await result.current.start([0])
    })
    expect(result.current.status).toEqual({ kind: 'stale' })
  })

  test('F16-T2-2: SearchablePanel disables invalid page scopes and App shows closed-panel error banner', async () => {
    const noop = () => {}
    const { rerender } = render(
      <SearchablePanel
        pages={[]}
        currentPage={0}
        status={{ kind: 'idle' }}
        onStart={noop}
        onCancel={noop}
        onClose={noop}
      />,
    )
    expect(screen.getByRole('button', { name: 'Make searchable' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Close' })).toBeEnabled()

    rerender(
      <SearchablePanel
        editScan
        pages={[1]}
        currentPage={0}
        status={{ kind: 'idle' }}
        onStart={noop}
        onCancel={noop}
        onClose={noop}
      />,
    )
    expect(screen.getByRole('button', { name: 'Recognize current page' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Close' })).toBeEnabled()
    cleanup()

    // App closed-panel error banner when user closes panel after prepare_searchable rejects
    const doc = makeDocInfo({ id: 31, path: '/test/scan-err.pdf', title: 'scan-err.pdf', pages: makePages(1) })
    mockAppInvoke(doc, {
      ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      prepare_searchable: async () => {
        throw { kind: 'Pdfium', message: 'Vision unavailable' } satisfies CoreError
      },
    })

    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('scan-err.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    const editToolbar = screen.getByRole('toolbar', { name: 'Edit' })
    const makeSearchableBtn = await within(editToolbar).findByRole('button', { name: 'Make searchable…' })
    await user.click(makeSearchableBtn)

    const panel = await screen.findByRole('region', { name: 'Searchable PDF' })
    await waitFor(() =>
      expect(within(panel).getByRole('status')).toHaveTextContent(
        'The PDF engine reported a problem: Vision unavailable',
      ),
    )

    await user.click(within(panel).getByRole('button', { name: 'Close' }))
    expect(screen.queryByRole('region', { name: 'Searchable PDF' })).not.toBeInTheDocument()
    expect(screen.getByRole('status')).toHaveTextContent(
      'The PDF engine reported a problem: Vision unavailable',
    )
  })

  test('F16-T2-3: useScanEditing autoStart error resets on source change and reconstruct_scan_edit failure leaves active null', async () => {
    const page1Deferred = makeDeferred<{ preparationId: string; lines: ScanEditLine[] }>()
    mockInvoke({
      prepare_scan_edit: async (args) => {
        const page = (args as { page: number }).page
        if (page === 0) throw new Error('Vision unsupported on page 0')
        if (page === 1) return await page1Deferred.promise
        return { preparationId: 'p2', lines: [] }
      },
      cancel_searchable: () => undefined,
      reconstruct_scan_edit: async () => {
        throw { kind: 'Pdfium', message: 'LaMa worker failed' } satisfies CoreError
      },
    })

    const source0: ScanEditSource = { doc: 40, revision: 1, page: 0, sourceVersion: 1 }
    const source1: ScanEditSource = { doc: 40, revision: 1, page: 1, sourceVersion: 1 }
    const source2: ScanEditSource = { doc: 40, revision: 1, page: 2, sourceVersion: 1 }

    const { result, rerender } = renderHook(
      ({ source, autoStart }: { source: ScanEditSource; autoStart: boolean }) =>
        useScanEditing(source, undefined, autoStart),
      { initialProps: { source: source0, autoStart: true } },
    )

    await waitFor(() =>
      expect(result.current.status).toEqual({
        kind: 'error',
        message: 'Error: Vision unsupported on page 0',
      }),
    )
    expect(result.current.prepared).toBeUndefined()

    // Moving to page 1 resets page 0's error and starts page 1
    rerender({ source: source1, autoStart: true })
    await waitFor(() => expect(result.current.status.kind).toBe('running'))

    // Moving to page 2 while page 1 is in flight cancels page 1 and ignores late rejection
    rerender({ source: source2, autoStart: false })
    expect(invokeCalls('cancel_searchable')).toContainEqual(['cancel_searchable', { doc: 40 }])
    await act(async () => {
      page1Deferred.reject(new Error('late stale rejection'))
      await Promise.resolve()
    })
    expect(result.current.status).toEqual({ kind: 'idle' })

    // (b) useTextEditing.openScan when reconstruct_scan_edit rejects
    const doc = makeDocInfo({ id: 40, revision: 1, pages: makePages(1) })
    const report = vi.fn()
    const applyEdit = vi.fn<ApplyTextEdit>(async () => doc)
    const line: ScanEditLine = {
      id: 9,
      text: 'Patterned scan line',
      rect: { x: 10, y: 20, w: 120, h: 16 },
      frame: { x: 10, y: 20, w: 120, h: 16 },
      paper: null,
      reconstructBackground: true,
      sizePt: 12,
      reason: null,
    }

    const textHook = renderHook(() =>
      useTextEditing({ doc, applyEdit, report, scanPreparationId: 'prep-rec' }),
    )
    await act(async () => {
      await textHook.result.current.openScan(0, 'prep-rec', line)
    })

    expect(report).toHaveBeenCalledWith({ kind: 'Pdfium', message: 'LaMa worker failed' })
    expect(textHook.result.current.reconstructing).toBe(false)
    expect(textHook.result.current.active).toBeNull()
  })

  test('F16-T2-4: ConversionDialog recovers on retry after onLoad failure and preserves edited Markdown if onRebuild fails', async () => {
    const onLoad = vi.fn<(pages: number[]) => Promise<string>>()
      .mockRejectedValueOnce({ kind: 'Pdfium', message: 'OCR failed' } satisfies CoreError)
      .mockResolvedValueOnce('# Extracted')
    const onRebuild = vi.fn<() => Promise<boolean>>().mockRejectedValueOnce(new Error('rebuild failed'))
    const onSave = vi.fn(async () => true)
    const onClose = vi.fn()

    const user = userEvent.setup()
    render(
      <ConversionDialog
        pageCount={1}
        currentPage={0}
        selected={[]}
        onLoad={onLoad}
        onSave={onSave}
        onRebuild={onRebuild}
        onClose={onClose}
      />,
    )

    await user.click(screen.getByRole('button', { name: 'Edit Markdown' }))
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'The PDF engine reported a problem: OCR failed',
    )

    // Retry succeeds and clears previous alert
    await user.click(screen.getByRole('button', { name: 'Edit Markdown' }))
    const textarea = await screen.findByRole('textbox', { name: 'Markdown' })
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    expect(textarea).toHaveValue('# Extracted')

    await user.clear(textarea)
    await user.type(textarea, '# Edited')
    await user.click(screen.getByRole('button', { name: 'Replace pages…' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('Error: rebuild failed')
    expect(screen.getByRole('dialog', { name: 'Convert document' })).toBeInTheDocument()
    expect(textarea).toHaveValue('# Edited')
    expect(onClose).not.toHaveBeenCalled()
  })

  test('F16-T2-5: SettingsView handles partial mount rejection and CoreError from install_scan_model', async () => {
    mockInvoke({
      scan_model_installed: async () => true,
      scan_model_enabled: async () => {
        throw new Error('settings store locked')
      },
    })

    render(<SettingsView />)
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not check whether LaMa is installed.')

    cleanup()
    mockInvoke({
      scan_model_installed: async () => false,
      scan_model_enabled: async () => false,
      install_scan_model: async () => {
        throw { kind: 'Io', message: 'disk full' } satisfies CoreError
      },
    })

    const user = userEvent.setup()
    render(<SettingsView />)
    const installBtn = await screen.findByRole('button', { name: 'Install Model' })
    await user.click(installBtn)

    expect(await screen.findByRole('alert')).toHaveTextContent('The file could not be read or written: disk full')
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument()
    expect(installBtn).toBeEnabled()
  })

  test('F16-T2-6: App remains fully responsive for Pages rotation, Text Box insertion, and mode switching after OCR failure', async () => {
    const doc = makeDocInfo({
      id: 50,
      path: '/test/recovery.pdf',
      title: 'recovery.pdf',
      revision: 1,
      pages: makePages(2),
    })
    let currentDoc = doc

    mockAppInvoke(doc, {
      open_document: () => currentDoc,
      ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      prepare_searchable: async () => {
        throw { kind: 'Pdfium', message: 'Vision worker crashed' } satisfies CoreError
      },
      rotate_pages: () => {
        currentDoc = { ...currentDoc, revision: 2, dirty: true, canUndo: true }
        return currentDoc
      },
      preview_text_box: () => ({ rect: { x: 40, y: 40, w: 120, h: 24 }, overlaps: [], exceedsPage: false, notices: [] }),
      insert_text_block: () => {
        currentDoc = { ...currentDoc, revision: 3, dirty: true, canUndo: true }
        return { info: currentDoc, notices: [] }
      },
    })

    const user = userEvent.setup()
    render(<App />)

    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('recovery.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    // Trigger Make searchable and observe rejection, then close panel
    const editToolbar = screen.getByRole('toolbar', { name: 'Edit' })
    await user.click(await within(editToolbar).findByRole('button', { name: 'Make searchable…' }))
    const ocrPanel = await screen.findByRole('region', { name: 'Searchable PDF' })
    await waitFor(() =>
      expect(within(ocrPanel).getByRole('status')).toHaveTextContent(
        'The PDF engine reported a problem: Vision worker crashed',
      ),
    )
    await user.click(within(ocrPanel).getByRole('button', { name: 'Close' }))

    // Switch to Pages tab and rotate
    const tools = screen.getByRole('tablist', { name: 'Tools' })
    await user.click(within(tools).getByRole('tab', { name: 'Pages' }))
    await user.click(screen.getByRole('button', { name: 'Rotate Right' }))
    await waitFor(() => expect(invokeCalls('rotate_pages')).toHaveLength(1))

    // Switch back to Edit tab and draw + commit a Text Box
    await user.click(within(tools).getByRole('tab', { name: 'Edit' }))
    await user.click(screen.getByRole('button', { name: 'Text Box' }))
    const drawLayer = screen.getAllByLabelText('Draw a text box')[0]
    const down = new MouseEvent('pointerdown', { bubbles: true, button: 0, clientX: 50, clientY: 50 })
    const up = new MouseEvent('pointerup', { bubbles: true, button: 0, clientX: 250, clientY: 90 })
    Object.defineProperty(down, 'pointerId', { value: 1 })
    Object.defineProperty(up, 'pointerId', { value: 1 })
    fireEvent(drawLayer, down)
    fireEvent(drawLayer, up)

    const editor = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    await user.type(editor, 'Recovered text')
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(invokeCalls('insert_text_block')).toHaveLength(1))

    // Mode toggle remains clean
    await user.click(screen.getByRole('radio', { name: 'Viewing' }))
    expect(screen.getByRole('radio', { name: 'Viewing' })).toBeChecked()
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    expect(screen.getByRole('radio', { name: 'Editing' })).toBeChecked()
  })
})

// ============================================================================
// Layer B — Post-M5 Gated Tests (activated via E2E_POST_M5=1)
// ============================================================================

describe('F16 Post-M5 — Explicit Vision capability gating via ocr_availability', () => {
  it.skipIf(!isPostM5())(
    'F16-M5-1: EditToolbar disables Make searchable and Edit scanned text with user-facing explanation when Vision is unavailable',
    async () => {
      const doc = makeDocInfo({ id: 101, path: '/test/m5-disabled.pdf', title: 'm5-disabled.pdf', pages: makePages(1) })
      mockAppInvoke(doc, {
        ocr_availability: () => VISION_UNAVAILABLE,
        scan_eligibility: () => ({ ocrPages: [0], scanEditPages: [0], availability: VISION_UNAVAILABLE }),
        ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
        scan_edit_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      })

      const user = userEvent.setup()
      render(<App />)
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('m5-disabled.pdf')
      await user.click(screen.getByRole('radio', { name: 'Editing' }))

      const editToolbar = screen.getByRole('toolbar', { name: 'Edit' })
      const makeSearchableBtn = await within(editToolbar).findByRole('button', { name: 'Make searchable…' })
      const editScanBtn = await within(editToolbar).findByRole('button', { name: 'Edit scanned text…' })
      expect(makeSearchableBtn).toBeDisabled()
      expect(editScanBtn).toBeDisabled()

      const makeTitle = makeSearchableBtn.getAttribute('title') ?? makeSearchableBtn.getAttribute('aria-description') ?? ''
      const editTitle = editScanBtn.getAttribute('title') ?? editScanBtn.getAttribute('aria-description') ?? ''
      expect(makeTitle).toMatch(/Apple Vision|macOS 13|unavailable/i)
      expect(editTitle).toMatch(/Apple Vision|macOS 13|unavailable/i)

      expect(invokeCalls('prepare_searchable')).toHaveLength(0)
      expect(invokeCalls('prepare_scan_edit')).toHaveLength(0)
    },
  )

  it.skipIf(!isPostM5())(
    'F16-M5-2: App suppresses suggestSearchable banner and recognizeOnEdit auto-start when ocr_availability is false',
    async () => {
      const doc = makeDocInfo({ id: 102, path: '/test/m5-suppress.pdf', title: 'm5-suppress.pdf', pages: makePages(1) })
      mockAppInvoke(doc, {
        ocr_availability: () => VISION_UNAVAILABLE,
        scan_eligibility: () => ({ ocrPages: [0], scanEditPages: [0], availability: VISION_UNAVAILABLE }),
        ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
        scan_edit_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      })

      const user = userEvent.setup()
      render(<App />)
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('m5-suppress.pdf')
      await user.click(screen.getByRole('radio', { name: 'Editing' }))

      await waitFor(() =>
        expect(invokeCalls('ocr_availability').length + invokeCalls('scan_eligibility').length).toBeGreaterThan(0),
      )
      expect(screen.queryByRole('region', { name: 'Scanned page' })).not.toBeInTheDocument()
      expect(invokeCalls('prepare_scan_edit')).toHaveLength(0)
      expect(invokeCalls('prepare_searchable')).toHaveLength(0)
    },
  )

  it.skipIf(!isPostM5())(
    'F16-M5-3: TextEditLayer falls back from invisibleText to canReplace and commits replace_unmapped_block when Vision is unavailable',
    async () => {
      const doc = makeDocInfo({ id: 103, path: '/test/m5-replace.pdf', title: 'm5-replace.pdf', pages: makePages(1) })
      const invisibleBlock = makeEditableBlock({
        id: 77,
        editable: false,
        reasons: ['invisibleText'],
        replaceRect: { x: 30, y: 60, w: 180, h: 18 },
        scanPatch: { x: 30, y: 60, w: 180, h: 18 },
        content: {
          paragraphs: [{
            align: 'left',
            kind: { type: 'plain' },
            runs: [{
              text: 'Invisible OCR block',
              style: {
                family: 'Helvetica',
                cssFamily: 'Helvetica, sans-serif',
                sizePt: 12,
                bold: false,
                italic: false,
                underline: false,
                color: '#000000',
              },
            }],
          }],
        },
      })

      mockAppInvoke(doc, {
        ocr_availability: () => VISION_UNAVAILABLE,
        scan_eligibility: () => ({ ocrPages: [0], scanEditPages: [0], availability: VISION_UNAVAILABLE }),
        ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
        scan_edit_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
        get_text_blocks: () => [invisibleBlock],
        preview_text_box: () => ({ rect: invisibleBlock.replaceRect!, overlaps: [], exceedsPage: false, notices: [] }),
        replace_unmapped_block: () => ({ info: { ...doc, revision: 2, dirty: true, canUndo: true }, notices: [] }),
      })

      const user = userEvent.setup()
      render(<App />)
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('m5-replace.pdf')
      await user.click(screen.getByRole('radio', { name: 'Editing' }))

      await user.click(await screen.findByRole('button', { name: 'Invisible OCR block' }))
      const editor = await screen.findByRole('textbox', { name: 'Edit PDF text' })
      await user.type(editor, ' replaced')
      await user.click(screen.getByRole('button', { name: 'Done' }))

      await waitFor(() => expect(invokeCalls('replace_unmapped_block')).toHaveLength(1))
      expect(invokeCalls('prepare_scan_edit')).toHaveLength(0)
    },
  )

  it.skipIf(!isPostM5())(
    'F16-M5-4: SettingsView shows unavailable Vision status and detail clearly in Scanned Text settings',
    async () => {
      mockInvoke({
        ocr_availability: () => VISION_UNAVAILABLE,
        scan_model_installed: async () => false,
        scan_model_enabled: async () => false,
      })

      render(<SettingsView />)
      const region = screen.getByRole('region', { name: 'Scanned Text' })
      await waitFor(() =>
        expect(within(region).getByText(/Apple Vision requires macOS 13 or newer|unavailable/i)).toBeInTheDocument(),
      )
      expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    },
  )

  it.skipIf(!isPostM5())(
    'F16-M5-5: Full non-OCR workflow (tiles, native text edit, rotate, save) succeeds with ocr_availability unavailable',
    async () => {
      const initialDoc = makeDocInfo({ id: 105, path: '/test/m5-nonocr.pdf', title: 'm5-nonocr.pdf', pages: makePages(2) })
      let currentDoc = initialDoc
      const block = makeEditableBlock({ id: 88, page: 0, revision: 1 })

      mockAppInvoke(initialDoc, {
        open_document: () => currentDoc,
        ocr_availability: () => VISION_UNAVAILABLE,
        scan_eligibility: () => ({ ocrPages: [], scanEditPages: [], availability: VISION_UNAVAILABLE }),
        get_text_blocks: () => [block],
        preview_text_layout: () => ({ rect: block.rect, overlaps: [], exceedsPage: false, notices: [] }),
        edit_text_block: () => {
          currentDoc = { ...currentDoc, revision: 2, dirty: true, canUndo: true }
          return { info: currentDoc, notices: [] }
        },
        rotate_pages: () => {
          currentDoc = { ...currentDoc, revision: 3, dirty: true, canUndo: true }
          return currentDoc
        },
        save_document: () => ({ path: initialDoc.path, backup: null, encryptionDropped: false }),
      })

      const user = userEvent.setup()
      render(<App />)
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('m5-nonocr.pdf')

      const tileImgs = within(screen.getByTestId('pageview')).getAllByRole('img')
      expect(tileImgs.length).toBeGreaterThan(0)
      expect(parseTileOrThumbSrc(tileImgs[0].getAttribute('src'))?.kind).toBe('tile')

      await user.click(screen.getByRole('radio', { name: 'Editing' }))
      await user.click(await screen.findByRole('button', { name: 'Native paragraph' }))
      const editor = await screen.findByRole('textbox', { name: 'Edit PDF text' })
      await user.type(editor, ' edited')
      await user.click(screen.getByRole('button', { name: 'Done' }))
      await waitFor(() => expect(invokeCalls('edit_text_block')).toHaveLength(1))

      const tools = screen.getByRole('tablist', { name: 'Tools' })
      await user.click(within(tools).getByRole('tab', { name: 'Pages' }))
      await user.click(screen.getByRole('button', { name: 'Rotate Right' }))
      await waitFor(() => expect(invokeCalls('rotate_pages')).toHaveLength(1))

      await user.click(within(tools).getByRole('tab', { name: 'File' }))
      await user.click(screen.getByRole('button', { name: 'Save' }))
      await waitFor(() => expect(invokeCalls('save_document')).toHaveLength(1))

      expect(invokeCalls('prepare_searchable')).toHaveLength(0)
      expect(invokeCalls('prepare_scan_edit')).toHaveLength(0)
      expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    },
  )
})
