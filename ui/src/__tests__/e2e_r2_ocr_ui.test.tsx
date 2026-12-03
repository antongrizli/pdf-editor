import { act, cleanup, render, renderHook, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Channel, invoke } from '@tauri-apps/api/core'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import App from '../App'
import { resetStartupForTests } from '../api/startup'
import type {
  DocInfo,
  OcrPageInfo,
  OcrProgress,
  ScanEditLine,
  TextBlock,
  TextTable,
} from '../api/types'
import { SearchablePanel } from '../ocr/SearchablePanel'
import { useScanEditing, type ScanEditSource } from '../ocr/useScanEditing'
import { useSearchable, type SearchableStatus } from '../ocr/useSearchable'
import ScanRecognitionRetry from '../textedit/ScanRecognitionRetry'
import { useTextBlocks } from '../textedit/useTextBlocks'
import { useTextTables } from '../textedit/useTextTables'
import type { ApplyTextEdit } from '../textedit/useTextEditing'
import {
  installDomViewportMocks,
  installTauriInternalsMock,
  makeDocInfo,
  makePages,
  type InvokeHandler,
  type TauriInternalsMock,
  type ViewportMockController,
} from './e2e_helpers'

vi.mock('@tauri-apps/api/core', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@tauri-apps/api/core')>()),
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

function isPostM5(): boolean {
  const proc = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process
  return proc?.env?.E2E_POST_M5 === '1' || import.meta.env.E2E_POST_M5 === '1'
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function extractChannel(args: unknown): Channel<OcrProgress> | undefined {
  if (typeof args !== 'object' || args === null || !('onProgress' in args)) return undefined
  const candidate = (args as { onProgress?: unknown }).onProgress
  return candidate instanceof Channel ? (candidate as Channel<OcrProgress>) : undefined
}

function callsOf(command: string): Array<[string, unknown]> {
  return vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === command) as Array<[string, unknown]>
}

function makeTextBlock(overrides: Partial<TextBlock> & { text?: string } = {}): TextBlock {
  const { text = 'Sample text', ...rest } = overrides
  return {
    id: 1,
    page: 0,
    revision: 1,
    rect: { x: 40, y: 60, w: 180, h: 20 },
    confidence: 0.99,
    editable: true,
    reasons: [],
    lineHeightPt: 14,
    content: {
      paragraphs: [
        {
          kind: { type: 'plain' },
          align: 'left',
          runs: [
            {
              text,
              style: {
                family: 'Noto Sans',
                cssFamily: '"Noto Sans", sans-serif',
                sizePt: 12,
                bold: false,
                italic: false,
                underline: false,
                color: '#000000',
              },
            },
          ],
        },
      ],
    },
    ...rest,
  }
}

function makeTextTable(overrides: Partial<TextTable> = {}): TextTable {
  return {
    id: 10,
    page: 0,
    revision: 1,
    rect: { x: 30, y: 100, w: 300, h: 80 },
    rows: 1,
    cols: 2,
    cells: [
      { row: 0, col: 0, block: 1, rect: { x: 30, y: 100, w: 150, h: 40 } },
      { row: 0, col: 1, block: 2, rect: { x: 180, y: 100, w: 150, h: 40 } },
    ],
    ...overrides,
  }
}

function makeScanLine(overrides: Partial<ScanEditLine> = {}): ScanEditLine {
  return {
    id: 7,
    text: 'Initial scan reading',
    rect: { x: 25, y: 30, w: 140, h: 18 },
    frame: { x: 25, y: 30, w: 140, h: 18 },
    paper: [235, 228, 210],
    sizePt: 12,
    reason: null,
    ...overrides,
  }
}

function installAppRouter(doc: DocInfo, overrides: Record<string, InvokeHandler> = {}) {
  const defaultHandlers: Record<string, InvokeHandler> = {
    take_startup_path: () => null,
    choose_open_path: () => doc.path,
    open_document: () => doc,
    close_document: () => undefined,
    get_outline: () => [],
    get_signature_state: () => ({ kind: 'none' }),
    form_info: () => ({ fields: 0, widgets: 0, xfa: false, hasSignatureFields: false }),
    list_font_families: () => [],
    list_annotations: () => [],
    list_page_images: () => [],
    list_page_objects: () => [],
    list_form_fields: () => [],
    get_text_blocks: () => [],
    get_text_tables: () => [],
    ocr_pages: () => ({ pages: doc.pages.map((p): OcrPageInfo => ({ page: p.index, eligible: false })) }),
    scan_edit_pages: () => ({ pages: doc.pages.map((p): OcrPageInfo => ({ page: p.index, eligible: false })) }),
    cancel_searchable: () => undefined,
    ocr_availability: () => ({
      available: true,
      platformSupported: true,
      osSupported: true,
      computeSupported: true,
      reason: null,
      detail: null,
    }),
    ...overrides,
  }

  vi.mocked(invoke).mockImplementation(async (command, args) => {
    const handler = defaultHandlers[command]
    if (!handler) {
      throw new Error(`Unexpected unmocked Tauri command: ${command}`)
    }
    return await handler(args as Record<string, unknown> | undefined)
  })
}

let tauri: TauriInternalsMock
let viewport: ViewportMockController

beforeEach(() => {
  localStorage.clear()
  win.label = 'main'
  win.closeHandler = undefined
  win.events = {}
  resetStartupForTests()
  vi.resetAllMocks()
  tauri = installTauriInternalsMock()
  viewport = installDomViewportMocks({ width: 1200, height: 800, dpr: 1 })
})

afterEach(() => {
  cleanup()
  viewport.restore()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

// ============================================================================
// F10: Parallel Multi-Page OCR, Channel Progress, Scan Editing & Retry
// ============================================================================

describe('F10 Tier 1 — Multi-page OCR progress, scan editing, and two-pass retry', () => {
  test('F10-T1-1: useSearchable streams Channel<OcrProgress> stages and commits searchable text', async () => {
    const prepareGate = deferred<{ preparationId: string; recognizedPages: number; skippedPages: number }>()
    const commitGate = deferred<DocInfo>()
    const updatedDoc = makeDocInfo({ id: 10, revision: 2, dirty: true, canUndo: true })
    let capturedChannel: Channel<OcrProgress> | undefined

    vi.mocked(invoke).mockImplementation(async (cmd, args) => {
      if (cmd === 'prepare_searchable') {
        capturedChannel = extractChannel(args)
        return await prepareGate.promise
      }
      if (cmd === 'commit_searchable') {
        return await commitGate.promise
      }
      return undefined
    })

    const applyEdit: ApplyTextEdit = vi.fn(async (edit) => await edit())
    const { result } = renderHook(() =>
      useSearchable({ docId: 10, revision: 1, sourceVersion: 0, applyEdit }),
    )

    let startPromise!: Promise<void>
    act(() => {
      startPromise = result.current.start([0, 1, 2])
    })

    await waitFor(() => expect(capturedChannel).toBeDefined())
    expect(result.current.status).toEqual({ kind: 'running' })

    act(() => {
      tauri.sendChannel(capturedChannel!, 0, { stage: 'waiting', completed: 0, total: 3, page: null })
    })
    expect(result.current.status).toEqual({
      kind: 'running',
      progress: { stage: 'waiting', completed: 0, total: 3, page: null },
    })

    act(() => {
      tauri.sendChannel(capturedChannel!, 1, { stage: 'rasterizing', completed: 0, total: 3, page: 0 })
    })
    expect(result.current.status).toEqual({
      kind: 'running',
      progress: { stage: 'rasterizing', completed: 0, total: 3, page: 0 },
    })

    act(() => {
      tauri.sendChannel(capturedChannel!, 2, { stage: 'recognizing', completed: 1, total: 3, page: 1 })
    })
    expect(result.current.status).toEqual({
      kind: 'running',
      progress: { stage: 'recognizing', completed: 1, total: 3, page: 1 },
    })

    act(() => {
      tauri.sendChannel(capturedChannel!, 3, { stage: 'prepared', completed: 3, total: 3, page: null })
    })
    expect(result.current.status).toEqual({
      kind: 'running',
      progress: { stage: 'prepared', completed: 3, total: 3, page: null },
    })

    await act(async () => {
      prepareGate.resolve({ preparationId: 'prep-f10', recognizedPages: 2, skippedPages: 1 })
      await Promise.resolve()
    })

    await waitFor(() => expect(result.current.status).toEqual({ kind: 'committing' }))
    expect(applyEdit).toHaveBeenCalledTimes(1)
    expect(invoke).toHaveBeenCalledWith('commit_searchable', { preparationId: 'prep-f10' })

    await act(async () => {
      commitGate.resolve(updatedDoc)
      await startPromise
    })

    expect(result.current.status).toEqual({ kind: 'complete', pages: 2, skipped: 1 })
  })

  test('F10-T1-2: SearchablePanel scope selection, live progress messages, and cancel button', async () => {
    const onStart = vi.fn()
    const onCancel = vi.fn()
    const onClose = vi.fn()

    const baseProps = {
      pages: [0, 1, 2],
      currentPage: 0,
      onStart,
      onCancel,
      onClose,
    }

    const { rerender } = render(<SearchablePanel {...baseProps} status={{ kind: 'idle' }} />)

    const currentRadio = screen.getByRole('radio', { name: 'Current page (1)' })
    const allRadio = screen.getByRole('radio', { name: 'All eligible pages (3)' })
    expect(currentRadio).toBeChecked()
    expect(allRadio).not.toBeChecked()
    expect(screen.queryByRole('button', { name: 'Cancel' })).not.toBeInTheDocument()

    const user = userEvent.setup()
    await user.click(screen.getByRole('button', { name: 'Make searchable' }))
    expect(onStart).toHaveBeenLastCalledWith([0])

    await user.click(allRadio)
    expect(allRadio).toBeChecked()
    await user.click(screen.getByRole('button', { name: 'Make searchable' }))
    expect(onStart).toHaveBeenLastCalledWith([0, 1, 2])

    const stages: Array<[SearchableStatus, string]> = [
      [{ kind: 'running' }, 'Starting recognition…'],
      [
        { kind: 'running', progress: { stage: 'waiting', completed: 0, total: 3, page: null } },
        'Waiting for the previous OCR request to finish…',
      ],
      [
        { kind: 'running', progress: { stage: 'rasterizing', completed: 1, total: 3, page: 1 } },
        'Preparing page 2 (2 of 3)…',
      ],
      [
        { kind: 'running', progress: { stage: 'recognizing', completed: 1, total: 3, page: 1 } },
        'Recognizing page 2 (2 of 3)…',
      ],
      [
        { kind: 'running', progress: { stage: 'prepared', completed: 3, total: 3, page: null } },
        'Recognition complete.',
      ],
    ]

    for (const [status, expected] of stages) {
      rerender(<SearchablePanel {...baseProps} status={status} />)
      expect(screen.getByRole('status')).toHaveTextContent(expected)
      const cancelBtn = screen.getByRole('button', { name: 'Cancel' })
      expect(cancelBtn).toBeEnabled()
      await user.click(cancelBtn)
    }
    expect(onCancel).toHaveBeenCalledTimes(stages.length)

    rerender(<SearchablePanel {...baseProps} status={{ kind: 'committing' }} />)
    expect(screen.getByRole('status')).toHaveTextContent('Verifying and applying searchable text…')
    expect(screen.queryByRole('button', { name: 'Cancel' })).not.toBeInTheDocument()

    rerender(<SearchablePanel {...baseProps} status={{ kind: 'complete', pages: 2, skipped: 1 }} />)
    expect(screen.getByRole('status')).toHaveTextContent('Made 2 pages searchable. Skipped 1.')
  })

  test('F10-T1-3: useScanEditing handles cached flow skipping recognizing and exposes prepared lines', async () => {
    const gate = deferred<{ preparationId: string; lines: ScanEditLine[] }>()
    let capturedChannel: Channel<OcrProgress> | undefined

    vi.mocked(invoke).mockImplementation(async (cmd, args) => {
      if (cmd === 'prepare_scan_edit') {
        capturedChannel = extractChannel(args)
        return await gate.promise
      }
      return undefined
    })

    const source: ScanEditSource = { doc: 4, revision: 2, page: 1, sourceVersion: 0 }
    const { result } = renderHook(() => useScanEditing(source))

    let promise!: Promise<void>
    act(() => {
      promise = result.current.start()
    })

    await waitFor(() => expect(capturedChannel).toBeDefined())
    act(() => {
      tauri.sendChannel(capturedChannel!, 0, { stage: 'rasterizing', completed: 0, total: 1, page: 1 })
      tauri.sendChannel(capturedChannel!, 1, { stage: 'prepared', completed: 1, total: 1, page: 1 })
    })
    expect(result.current.status).toEqual({
      kind: 'running',
      progress: { stage: 'prepared', completed: 1, total: 1, page: 1 },
    })

    const line = makeScanLine({ id: 12, text: 'Cached scan line' })
    await act(async () => {
      gate.resolve({ preparationId: 'scan-cached', lines: [line] })
      await promise
    })

    expect(result.current.status).toEqual({ kind: 'idle' })
    expect(result.current.prepared).toEqual({ preparationId: 'scan-cached', lines: [line] })
  })

  test('F10-T1-4: ScanRecognitionRetry previews crop, lists two-pass readings, and picks on user click', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      preview: [137, 80, 78, 71],
      readings: [
        { method: 'Original crop', text: '0l.12.2024' },
        { method: 'Adjusted contrast', text: '01.12.2024' },
      ],
    })

    const onPick = vi.fn()
    render(<ScanRecognitionRetry preparationId="prep-9" lineId={3} onPick={onPick} disabled={false} />)
    const user = userEvent.setup()

    await user.click(screen.getByRole('button', { name: 'Retry Recognition' }))
    expect(invoke).toHaveBeenCalledWith('retry_scan_line', { preparationId: 'prep-9', lineId: 3 })

    const img = await screen.findByRole('img', { name: 'Original scanned line' })
    expect(img).toHaveAttribute('src', `data:image/png;base64,${btoa('\x89PNG')}`)
    expect(onPick).not.toHaveBeenCalled()

    const origBtn = screen.getByRole('button', { name: 'Original crop 0l.12.2024' })
    const contrastBtn = screen.getByRole('button', { name: 'Adjusted contrast 01.12.2024' })
    expect(origBtn).toBeEnabled()
    expect(contrastBtn).toBeEnabled()

    await user.click(contrastBtn)
    expect(onPick).toHaveBeenCalledTimes(1)
    expect(onPick).toHaveBeenCalledWith('01.12.2024')
    expect(screen.queryByRole('img', { name: 'Original scanned line' })).not.toBeInTheDocument()
  })

  test('F10-T1-5: App full scan-edit flow retries line, picks contrast reading, and commits scan edit', async () => {
    const doc = makeDocInfo({ id: 62, path: '/test/scan-full.pdf', title: 'scan-full.pdf', pages: makePages(1) })
    const line = makeScanLine({ id: 5, text: '0l.12.2024', paper: [228, 214, 196] })
    const committedDoc = { ...doc, revision: 2, dirty: true, canUndo: true }

    installAppRouter(doc, {
      ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      scan_edit_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      prepare_scan_edit: () => ({ preparationId: 'prep-app', lines: [line] }),
      retry_scan_line: () => ({
        preview: [137, 80, 78, 71],
        readings: [
          { method: 'Original crop', text: '0l.12.2024' },
          { method: 'Adjusted contrast', text: '01.12.2024' },
        ],
      }),
      preview_scan_edit: () => ({
        rect: line.frame,
        overlaps: [],
        exceedsPage: false,
        overflowsFrame: false,
        notices: [],
      }),
      commit_scan_edit: () => ({ info: committedDoc, notices: [] }),
    })

    const user = userEvent.setup()
    const { container } = render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('scan-full.pdf')

    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    const linesGroup = await screen.findByRole('group', { name: 'Recognized scan lines' })
    await user.click(within(linesGroup).getByRole('button', { name: '0l.12.2024' }))

    expect(container.querySelector('.tiptap')).toHaveTextContent('0l.12.2024')
    expect(container.querySelector<HTMLElement>('.ocr-scan-patch')?.style.backgroundColor).toBe('rgb(228, 214, 196)')

    await user.click(screen.getByRole('button', { name: 'Retry Recognition' }))
    const contrastReading = await screen.findByRole('button', { name: 'Adjusted contrast 01.12.2024' })
    await user.click(contrastReading)
    expect(container.querySelector('.tiptap')).toHaveTextContent('01.12.2024')

    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(callsOf('commit_scan_edit')).toHaveLength(1))
    expect(callsOf('commit_scan_edit')[0][1]).toMatchObject({
      preparationId: 'prep-app',
      lineId: 5,
    })
    expect(JSON.stringify(callsOf('commit_scan_edit')[0][1])).toContain('01.12.2024')
  })
})

describe('F10 Tier 2 — OCR empty results, duplicate calls, errors, stale guards & chunking', () => {
  test('F10-T2-1: useSearchable handles empty recognizedPages and ignores duplicate/empty starts', async () => {
    const prepareGate = deferred<{ preparationId: string; recognizedPages: number; skippedPages: number }>()
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === 'prepare_searchable') return await prepareGate.promise
      return undefined
    })

    const applyEdit: ApplyTextEdit = vi.fn(async () => null)
    const { result } = renderHook(() =>
      useSearchable({ docId: 11, revision: 1, sourceVersion: 0, applyEdit }),
    )

    // Empty pages array is a no-op
    await act(async () => {
      await result.current.start([])
    })
    expect(invoke).not.toHaveBeenCalled()
    expect(result.current.status).toEqual({ kind: 'idle' })

    // Start valid run and attempt duplicate start while running
    let first!: Promise<void>
    act(() => {
      first = result.current.start([0, 1])
      void result.current.start([0, 1])
    })

    await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(1))
    await act(async () => {
      prepareGate.resolve({ preparationId: '', recognizedPages: 0, skippedPages: 2 })
      await first
    })

    expect(result.current.status).toEqual({ kind: 'empty' })
    expect(callsOf('commit_searchable')).toHaveLength(0)
    expect(applyEdit).not.toHaveBeenCalled()
  })

  test('F10-T2-2: useSearchable maps CoreErrors and silent applyEdit null to expected statuses', async () => {
    const applyEdit: ApplyTextEdit = vi.fn(async (edit) => await edit())

    const { result } = renderHook(() =>
      useSearchable({ docId: 12, revision: 1, sourceVersion: 0, applyEdit }),
    )

    vi.mocked(invoke).mockRejectedValueOnce({ kind: 'Cancelled' })
    await act(async () => {
      await result.current.start([0])
    })
    expect(result.current.status).toEqual({ kind: 'cancelled' })

    vi.mocked(invoke).mockRejectedValueOnce({ kind: 'Stale' })
    await act(async () => {
      await result.current.start([0])
    })
    expect(result.current.status).toEqual({ kind: 'stale' })

    vi.mocked(invoke).mockRejectedValueOnce({ kind: 'WorkerGone' })
    await act(async () => {
      await result.current.start([0])
    })
    expect(result.current.status).toEqual({
      kind: 'error',
      message: 'The rendering engine stopped unexpectedly. Please restart the app.',
    })

    // applyEdit returns null without calling onError -> cancel_searchable + stale
    const discardApply: ApplyTextEdit = vi.fn(async () => null)
    const { result: r2 } = renderHook(() =>
      useSearchable({ docId: 12, revision: 1, sourceVersion: 0, applyEdit: discardApply }),
    )
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === 'prepare_searchable') {
        return { preparationId: 'prep-lost', recognizedPages: 1, skippedPages: 0 }
      }
      return undefined
    })

    await act(async () => {
      await r2.current.start([0])
    })
    expect(r2.current.status).toEqual({ kind: 'stale' })
    expect(invoke).toHaveBeenCalledWith('cancel_searchable', { doc: 12 })
  })

  test('F10-T2-3: useScanEditing cancels on source change, handles empty lines, and ignores late progress', async () => {
    const gate = deferred<{ preparationId: string; lines: ScanEditLine[] }>()
    let capturedChannel: Channel<OcrProgress> | undefined
    vi.mocked(invoke).mockImplementation(async (cmd, args) => {
      if (cmd === 'prepare_scan_edit') {
        capturedChannel = extractChannel(args)
        return await gate.promise
      }
      return undefined
    })

    const sourceA: ScanEditSource = { doc: 20, revision: 1, page: 0, sourceVersion: 0 }
    const sourceB: ScanEditSource = { doc: 20, revision: 2, page: 0, sourceVersion: 0 }

    const { result, rerender } = renderHook(
      ({ src }: { src: ScanEditSource }) => useScanEditing(src),
      { initialProps: { src: sourceA } },
    )

    act(() => {
      void result.current.start()
    })
    await waitFor(() => expect(capturedChannel).toBeDefined())

    // Changing source cancels previous run
    rerender({ src: sourceB })
    expect(invoke).toHaveBeenCalledWith('cancel_searchable', { doc: 20 })
    expect(result.current.status).toEqual({ kind: 'idle' })

    // Resolve A silently; B should remain idle
    await act(async () => {
      gate.resolve({ preparationId: 'stale-prep', lines: [makeScanLine()] })
      await Promise.resolve()
    })
    expect(result.current.prepared).toBeUndefined()

    // Empty lines -> release() + empty status; late progress ignored after resolve
    const emptyGate = deferred<{ preparationId: string; lines: ScanEditLine[] }>()
    let emptyChan: Channel<OcrProgress> | undefined
    vi.mocked(invoke).mockImplementation(async (cmd, args) => {
      if (cmd === 'prepare_scan_edit') {
        emptyChan = extractChannel(args)
        return await emptyGate.promise
      }
      return undefined
    })

    let p2!: Promise<void>
    act(() => {
      p2 = result.current.start()
    })
    await waitFor(() => expect(emptyChan).toBeDefined())
    act(() => {
      tauri.sendChannel(emptyChan!, 0, { stage: 'rasterizing', completed: 0, total: 1, page: 0 })
    })
    await act(async () => {
      emptyGate.resolve({ preparationId: '', lines: [] })
      await p2
    })
    expect(result.current.status).toEqual({ kind: 'empty' })
    expect(invoke).toHaveBeenCalledWith('cancel_searchable', { doc: 20 })

    // Late progress message after resolution must not flip status back to running
    act(() => {
      tauri.sendChannel(emptyChan!, 1, { stage: 'recognizing', completed: 0, total: 1, page: 0 })
    })
    expect(result.current.status).toEqual({ kind: 'empty' })
  })

  test('F10-T2-4: ScanRecognitionRetry enforces single-flight, empty readings, error mapping, and unmount safety', async () => {
    const firstGate = deferred<{ preview: number[]; readings: Array<{ method: string; text: string }> }>()
    vi.mocked(invoke).mockImplementationOnce(async () => await firstGate.promise)

    const onPick = vi.fn()
    const { rerender, unmount } = render(
      <ScanRecognitionRetry preparationId="p1" lineId={1} onPick={onPick} disabled={false} />,
    )
    const user = userEvent.setup()
    const btn = screen.getByRole('button', { name: 'Retry Recognition' })

    await user.click(btn)
    expect(btn).toBeDisabled()
    expect(screen.getByRole('status')).toHaveTextContent('Re-reading the scan line…')
    await user.click(btn)
    expect(callsOf('retry_scan_line')).toHaveLength(1)

    await act(async () => {
      firstGate.resolve({ preview: [137, 80, 78, 71], readings: [] })
      await Promise.resolve()
    })
    expect(await screen.findByRole('status')).toHaveTextContent(
      'No alternative reading found. You can type the correction.',
    )

    // CoreError::Stale -> describeError
    vi.mocked(invoke).mockRejectedValueOnce({ kind: 'Stale' })
    await user.click(screen.getByRole('button', { name: 'Retry Recognition' }))
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'The page changed while you were editing, so the edit was not applied.',
    )

    // Non-CoreError -> generic fallback
    vi.mocked(invoke).mockRejectedValueOnce(new Error('boom'))
    await user.click(screen.getByRole('button', { name: 'Retry Recognition' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not retry recognition.')

    // Unmount while pending suppresses state updates
    const unmountGate = deferred<{ preview: number[]; readings: Array<{ method: string; text: string }> }>()
    vi.mocked(invoke).mockImplementationOnce(async () => await unmountGate.promise)
    rerender(<ScanRecognitionRetry preparationId="p1" lineId={2} onPick={onPick} disabled={false} />)
    await user.click(screen.getByRole('button', { name: 'Retry Recognition' }))
    unmount()
    await act(async () => {
      unmountGate.resolve({ preview: [1, 2], readings: [{ method: 'Original crop', text: 'late' }] })
      await Promise.resolve()
    })
    expect(onPick).not.toHaveBeenCalled()
  })

  test('F10-T2-5: ScanRecognitionRetry chunks >8192-byte PNG previews and honors disabled state', async () => {
    const bigPreview = Array.from({ length: 20_000 }, (_, i) => (i * 7) % 256)
    vi.mocked(invoke).mockResolvedValueOnce({
      preview: bigPreview,
      readings: [{ method: 'Adjusted contrast', text: 'Big preview text' }],
    })

    const onPick = vi.fn()
    const { rerender } = render(
      <ScanRecognitionRetry preparationId="p-big" lineId={9} onPick={onPick} disabled={false} />,
    )
    const user = userEvent.setup()
    await user.click(screen.getByRole('button', { name: 'Retry Recognition' }))

    const img = await screen.findByRole('img', { name: 'Original scanned line' })
    const src = img.getAttribute('src') ?? ''
    expect(src.startsWith('data:image/png;base64,')).toBe(true)
    const decoded = atob(src.replace('data:image/png;base64,', ''))
    expect(decoded.length).toBe(20_000)

    rerender(<ScanRecognitionRetry preparationId="p-big" lineId={9} onPick={onPick} disabled />)
    expect(screen.getByRole('button', { name: 'Retry Recognition' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Adjusted contrast Big preview text' })).toBeDisabled()
    expect(onPick).not.toHaveBeenCalled()
  })
})

// ============================================================================
// F11: Native-DPI Cap, Accurate Default & Opt-In Tradeoffs
// ============================================================================

describe('F11 Tier 1 — Accurate default preservation & automatic language detection', () => {
  test('F11-T1-1: useSearchable sends languages: [] without Fast/lower-DPI override by default', async () => {
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === 'prepare_searchable') {
        return { preparationId: 'prep-acc', recognizedPages: 2, skippedPages: 0 }
      }
      if (cmd === 'commit_searchable') {
        return makeDocInfo({ id: 5, revision: 2 })
      }
      return undefined
    })

    const applyEdit: ApplyTextEdit = vi.fn(async (edit) => await edit())
    const { result } = renderHook(() =>
      useSearchable({ docId: 5, revision: 1, sourceVersion: 0, applyEdit }),
    )

    await act(async () => {
      await result.current.start([0, 1])
    })

    expect(callsOf('prepare_searchable')).toHaveLength(1)
    const payload = callsOf('prepare_searchable')[0][1] as Record<string, unknown>
    expect(payload).toMatchObject({ doc: 5, revision: 1, pages: [0, 1], languages: [] })
    expect(payload.options).toBeUndefined()
  })

  test('F11-T1-2: useScanEditing sends languages: [] by default and autoStart triggers once per source', async () => {
    vi.mocked(invoke).mockResolvedValue({
      preparationId: 'prep-scan-acc',
      lines: [makeScanLine()],
    })

    const source: ScanEditSource = { doc: 8, revision: 3, page: 2, sourceVersion: 0 }
    const { result, rerender } = renderHook(
      ({ src }: { src: ScanEditSource }) => useScanEditing(src, undefined, true),
      { initialProps: { src: source } },
    )

    await waitFor(() => expect(result.current.prepared?.preparationId).toBe('prep-scan-acc'))
    rerender({ src: source })

    expect(callsOf('prepare_scan_edit')).toHaveLength(1)
    const payload = callsOf('prepare_scan_edit')[0][1] as Record<string, unknown>
    expect(payload).toMatchObject({ doc: 8, revision: 3, page: 2, languages: [] })
    expect(payload.options).toBeUndefined()
  })

  test('F11-T1-3: SearchablePanel preserves automatic detection notice despite stale localStorage languages', () => {
    localStorage.setItem('pdf-editor.ocr.languages', JSON.stringify(['en-US', 'uk-UA']))
    render(
      <SearchablePanel
        pages={[0, 1]}
        currentPage={0}
        status={{ kind: 'idle' }}
        onStart={vi.fn()}
        onCancel={vi.fn()}
        onClose={vi.fn()}
      />,
    )

    expect(screen.getByText('Language is detected automatically.')).toBeInTheDocument()
    expect(screen.queryByRole('combobox')).not.toBeInTheDocument()
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument()
  })

  test('F11-T1-4: App Make searchable flow passes languages: [] and current/eligible pages', async () => {
    const doc = makeDocInfo({ id: 70, path: '/test/f11-search.pdf', title: 'f11-search.pdf', pages: makePages(2) })
    installAppRouter(doc, {
      ocr_pages: () => ({ pages: [{ page: 0, eligible: true }, { page: 1, eligible: true }] }),
      scan_edit_pages: () => ({ pages: [{ page: 0, eligible: false }, { page: 1, eligible: false }] }),
      prepare_searchable: () => ({ preparationId: 'prep-app-acc', recognizedPages: 1, skippedPages: 0 }),
      commit_searchable: () => ({ ...doc, revision: 2, dirty: true, canUndo: true }),
    })

    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('f11-search.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    const banner = await screen.findByRole('region', { name: 'Scanned page' })
    await user.click(within(banner).getByRole('button', { name: 'Make searchable…' }))

    await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(1))
    expect(callsOf('prepare_searchable')[0][1]).toMatchObject({
      doc: 70,
      revision: 1,
      pages: [0],
      languages: [],
    })
    expect(callsOf('ocr_languages')).toEqual([])
  })

  test('F11-T1-5: App recognizeOnEdit flow runs prepare_scan_edit with languages: [] and skips ocr_languages', async () => {
    const doc = makeDocInfo({ id: 71, path: '/test/f11-edit.pdf', title: 'f11-edit.pdf', pages: makePages(1) })
    installAppRouter(doc, {
      ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      scan_edit_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      prepare_scan_edit: () => ({ preparationId: 'prep-71', lines: [makeScanLine()] }),
    })

    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('f11-edit.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    await screen.findByRole('group', { name: 'Recognized scan lines' })
    expect(callsOf('prepare_scan_edit')).toHaveLength(1)
    expect(callsOf('prepare_scan_edit')[0][1]).toMatchObject({
      doc: 71,
      revision: 1,
      page: 0,
      languages: [],
    })
    expect(callsOf('ocr_languages')).toEqual([])
  })
})

describe('F11 Tier 2 — Ineligible pages, committing lock, and mid-run document/revision changes', () => {
  test('F11-T2-1: SearchablePanel disables Current page when currentPage is ineligible and starts all eligible pages', async () => {
    const onStart = vi.fn()
    render(
      <SearchablePanel
        pages={[1, 2]}
        currentPage={0}
        status={{ kind: 'idle' }}
        onStart={onStart}
        onCancel={vi.fn()}
        onClose={vi.fn()}
      />,
    )

    const currentRadio = screen.getByRole('radio', { name: 'Current page (1)' })
    const allRadio = screen.getByRole('radio', { name: 'All eligible pages (2)' })
    expect(currentRadio).toBeDisabled()
    expect(currentRadio).not.toBeChecked()
    expect(allRadio).toBeChecked()

    const user = userEvent.setup()
    await user.click(screen.getByRole('button', { name: 'Make searchable' }))
    expect(onStart).toHaveBeenCalledWith([1, 2])
  })

  test('F11-T2-2: SearchablePanel disables primary action when pages is empty or editScan page is ineligible', async () => {
    const onStart = vi.fn()
    const { rerender } = render(
      <SearchablePanel
        pages={[]}
        currentPage={0}
        status={{ kind: 'idle' }}
        onStart={onStart}
        onCancel={vi.fn()}
        onClose={vi.fn()}
      />,
    )

    const makeBtn = screen.getByRole('button', { name: 'Make searchable' })
    expect(makeBtn).toBeDisabled()
    const user = userEvent.setup()
    await user.click(makeBtn)
    expect(onStart).not.toHaveBeenCalled()

    rerender(
      <SearchablePanel
        editScan
        pages={[1]}
        currentPage={0}
        status={{ kind: 'idle' }}
        onStart={onStart}
        onCancel={vi.fn()}
        onClose={vi.fn()}
      />,
    )
    const editBtn = screen.getByRole('button', { name: 'Recognize current page' })
    expect(editBtn).toBeDisabled()
    expect(screen.queryByRole('radio')).not.toBeInTheDocument()
  })

  test('F11-T2-3: SearchablePanel disables scope and action controls when disabled or committing, keeping Close enabled', () => {
    const { rerender } = render(
      <SearchablePanel
        pages={[0, 1]}
        currentPage={0}
        disabled
        status={{ kind: 'idle' }}
        onStart={vi.fn()}
        onCancel={vi.fn()}
        onClose={vi.fn()}
      />,
    )

    expect(screen.getByRole('radio', { name: 'Current page (1)' })).toBeDisabled()
    expect(screen.getByRole('radio', { name: 'All eligible pages (2)' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Make searchable' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Close' })).toBeEnabled()

    rerender(
      <SearchablePanel
        pages={[0, 1]}
        currentPage={0}
        status={{ kind: 'committing' }}
        onStart={vi.fn()}
        onCancel={vi.fn()}
        onClose={vi.fn()}
      />,
    )
    expect(screen.getByRole('radio', { name: 'Current page (1)' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Make searchable' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Close' })).toBeEnabled()
  })

  test('F11-T2-4: useSearchable refuses cancel() while status.kind is committing', async () => {
    const commitGate = deferred<DocInfo>()
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === 'prepare_searchable') {
        return { preparationId: 'prep-commit', recognizedPages: 1, skippedPages: 0 }
      }
      if (cmd === 'commit_searchable') {
        return await commitGate.promise
      }
      return undefined
    })

    const applyEdit: ApplyTextEdit = vi.fn(async (edit) => await edit())
    const { result } = renderHook(() =>
      useSearchable({ docId: 30, revision: 1, sourceVersion: 0, applyEdit }),
    )

    let startPromise!: Promise<void>
    act(() => {
      startPromise = result.current.start([0])
    })

    await waitFor(() => expect(result.current.status).toEqual({ kind: 'committing' }))

    act(() => {
      result.current.cancel()
    })

    expect(callsOf('cancel_searchable')).toHaveLength(0)
    expect(result.current.status).toEqual({ kind: 'committing' })

    await act(async () => {
      commitGate.resolve(makeDocInfo({ id: 30, revision: 2 }))
      await startPromise
    })
    expect(result.current.status).toEqual({ kind: 'complete', pages: 1, skipped: 0 })
  })

  test('F11-T2-5: useSearchable resets to idle on docId change vs stale on revision change mid-run', async () => {
    const gateA = deferred<{ preparationId: string; recognizedPages: number; skippedPages: number }>()
    const gateB = deferred<{ preparationId: string; recognizedPages: number; skippedPages: number }>()
    let runCount = 0
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === 'prepare_searchable') {
        runCount += 1
        return runCount === 1 ? await gateA.promise : await gateB.promise
      }
      return undefined
    })

    const applyEdit: ApplyTextEdit = vi.fn(async (edit) => await edit())
    const { result, rerender } = renderHook(
      (props: { docId: number | null; revision: number | undefined; sourceVersion: number }) =>
        useSearchable({ ...props, applyEdit }),
      { initialProps: { docId: 40, revision: 1, sourceVersion: 0 } },
    )

    act(() => {
      void result.current.start([0])
    })
    await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(1))

    // Revision bump mid-run -> cancels + sets 'stale'
    rerender({ docId: 40, revision: 2, sourceVersion: 0 })
    expect(invoke).toHaveBeenCalledWith('cancel_searchable', { doc: 40 })
    expect(result.current.status).toEqual({ kind: 'stale' })

    // Start new run on doc 40 rev 2, then switch docId -> cancels old doc + resets to 'idle'
    act(() => {
      void result.current.start([0])
    })
    await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(2))

    rerender({ docId: 41, revision: 1, sourceVersion: 0 })
    expect(result.current.status).toEqual({ kind: 'idle' })
    expect(callsOf('cancel_searchable')).toHaveLength(2)

    await act(async () => {
      gateA.resolve({ preparationId: 'a', recognizedPages: 1, skippedPages: 0 })
      gateB.resolve({ preparationId: 'b', recognizedPages: 1, skippedPages: 0 })
      await Promise.resolve()
    })
  })

  test.skipIf(!isPostM5())(
    'F11-POST-M5-1: SearchablePanel defaults to Accurate and sends Fast/lower-DPI only on explicit opt-in',
    async () => {
      const doc = makeDocInfo({ id: 75, path: '/test/post-m5-optin.pdf', title: 'post-m5-optin.pdf', pages: makePages(2) })
      installAppRouter(doc, {
        scan_eligibility: () => ({
          ocrPages: [0, 1],
          scanEditPages: [],
          availability: {
            available: true,
            platformSupported: true,
            osSupported: true,
            computeSupported: true,
            reason: null,
            detail: null,
          },
        }),
        ocr_pages: () => ({ pages: [{ page: 0, eligible: true }, { page: 1, eligible: true }] }),
        scan_edit_pages: () => ({ pages: [{ page: 0, eligible: false }, { page: 1, eligible: false }] }),
        prepare_searchable: () => ({ preparationId: 'prep-fast', recognizedPages: 1, skippedPages: 0 }),
        commit_searchable: () => ({ ...doc, revision: 2, dirty: true, canUndo: true }),
      })

      const user = userEvent.setup()
      render(<App />)
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('post-m5-optin.pdf')
      await user.click(screen.getByRole('radio', { name: 'Editing' }))

      const banner = await screen.findByRole('region', { name: 'Scanned page' })
      await user.click(within(banner).getByRole('button', { name: 'Make searchable…' }))
      await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(1))
      const firstArgs = callsOf('prepare_searchable')[0][1] as Record<string, unknown>
      expect(JSON.stringify(firstArgs)).not.toMatch(/fast/i)

      const panel = await screen.findByRole('region', { name: 'Searchable PDF' })
      await waitFor(() => expect(within(panel).getByRole('button', { name: 'Make searchable' })).toBeEnabled())

      const fastToggle = within(panel).queryByRole('checkbox', { name: /fast/i })
        ?? within(panel).queryByRole('radio', { name: /fast/i })
      expect(fastToggle).not.toBeNull()
      if (fastToggle) {
        await user.click(fastToggle)
      }
      await waitFor(() => expect(within(panel).getByRole('button', { name: 'Make searchable' })).toBeEnabled())
      await user.click(within(panel).getByRole('button', { name: 'Make searchable' }))
      await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(2))
      const secondArgs = callsOf('prepare_searchable')[1][1] as Record<string, unknown>
      expect(JSON.stringify(secondArgs)).toMatch(/fast/i)
    },
  )

  test.skipIf(!isPostM5())(
    'F11-POST-M5-2: Toggling back from opt-in Fast mode to Accurate restores accurate default options',
    async () => {
      const doc = makeDocInfo({ id: 76, path: '/test/post-m5-restore.pdf', title: 'post-m5-restore.pdf', pages: makePages(1) })
      installAppRouter(doc, {
        scan_eligibility: () => ({
          ocrPages: [0],
          scanEditPages: [],
          availability: {
            available: true,
            platformSupported: true,
            osSupported: true,
            computeSupported: true,
            reason: null,
            detail: null,
          },
        }),
        ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
        prepare_searchable: () => ({ preparationId: 'prep-restore', recognizedPages: 1, skippedPages: 0 }),
        commit_searchable: () => ({ ...doc, revision: 2, dirty: true, canUndo: true }),
      })

      const user = userEvent.setup()
      render(<App />)
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('post-m5-restore.pdf')
      await user.click(screen.getByRole('radio', { name: 'Editing' }))

      const banner = await screen.findByRole('region', { name: 'Scanned page' })
      await user.click(within(banner).getByRole('button', { name: 'Make searchable…' }))
      await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(1))

      const panel = await screen.findByRole('region', { name: 'Searchable PDF' })
      await waitFor(() => expect(within(panel).getByRole('button', { name: 'Make searchable' })).toBeEnabled())

      const fastToggle = within(panel).queryByRole('checkbox', { name: /fast/i })
        ?? within(panel).queryByRole('radio', { name: /fast/i })
      const accurateToggle = within(panel).queryByRole('radio', { name: /accurate/i }) ?? fastToggle
      expect(fastToggle).not.toBeNull()
      if (fastToggle) await user.click(fastToggle)
      if (accurateToggle) await user.click(accurateToggle)

      await waitFor(() => expect(within(panel).getByRole('button', { name: 'Make searchable' })).toBeEnabled())
      await user.click(within(panel).getByRole('button', { name: 'Make searchable' }))
      await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(2))
      const restoredArgs = callsOf('prepare_searchable')[1][1] as Record<string, unknown>
      expect(JSON.stringify(restoredArgs)).not.toMatch(/"fast"/i)
    },
  )
})

// ============================================================================
// F14: Native Text Detection Caching, Stale Guards & Scan-Eligibility Dedup
// ============================================================================

describe('F14 Tier 1 — Text/table detection window caching, overlays & scan routing', () => {
  test('F14-T1-1: useTextBlocks fetches [page-1..page+1] window and reuses cache on adjacent turns', async () => {
    const doc = makeDocInfo({ id: 80, revision: 5, pages: makePages(5) })
    vi.mocked(invoke).mockImplementation(async (cmd, args) => {
      if (cmd === 'get_text_blocks') {
        const page = (args as { page: number }).page
        return [makeTextBlock({ id: page + 1, page, revision: 5, text: `Page ${page}` })]
      }
      return []
    })

    const onError = vi.fn()
    const { result, rerender } = renderHook(
      ({ page }: { page: number }) => useTextBlocks(doc, page, true, onError),
      { initialProps: { page: 2 } },
    )

    await waitFor(() => expect(result.current.size).toBe(3))
    expect(callsOf('get_text_blocks').map(([, a]) => (a as { page: number }).page)).toEqual([1, 2, 3])

    // Navigating to page 3 only fetches page 4 (pages 2 and 3 are cached for 80:5)
    rerender({ page: 3 })
    await waitFor(() => expect(result.current.has(4)).toBe(true))
    expect(callsOf('get_text_blocks').map(([, a]) => (a as { page: number }).page)).toEqual([1, 2, 3, 4])

    // Navigating back to page 2 issues 0 extra IPC calls
    rerender({ page: 2 })
    expect(callsOf('get_text_blocks')).toHaveLength(4)
    expect(onError).not.toHaveBeenCalled()
  })

  test('F14-T1-2: useTextTables fetches [page-1..page+1] window and reuses cache on adjacent turns', async () => {
    const doc = makeDocInfo({ id: 81, revision: 4, pages: makePages(5) })
    vi.mocked(invoke).mockImplementation(async (cmd, args) => {
      if (cmd === 'get_text_tables') {
        const page = (args as { page: number }).page
        return [makeTextTable({ id: 100 + page, page, revision: 4 })]
      }
      return []
    })

    const { result, rerender } = renderHook(
      ({ page }: { page: number }) => useTextTables(doc, page, true),
      { initialProps: { page: 2 } },
    )

    await waitFor(() => expect(result.current.size).toBe(3))
    expect(callsOf('get_text_tables').map(([, a]) => (a as { page: number }).page)).toEqual([1, 2, 3])

    rerender({ page: 1 })
    await waitFor(() => expect(result.current.has(0)).toBe(true))
    expect(callsOf('get_text_tables').map(([, a]) => (a as { page: number }).page)).toEqual([1, 2, 3, 0])

    rerender({ page: 2 })
    expect(callsOf('get_text_tables')).toHaveLength(4)
  })

  test('F14-T1-3: App Editing mode loads blocks & tables and renders BlockOutlines + TableOverlay', async () => {
    const doc = makeDocInfo({ id: 82, path: '/test/native-table.pdf', title: 'native-table.pdf', pages: makePages(1) })
    const block = makeTextBlock({ id: 1, page: 0, revision: 1, text: 'Quarterly Revenue' })
    const table = makeTextTable({ id: 20, page: 0, revision: 1 })

    installAppRouter(doc, {
      get_text_blocks: () => [block],
      get_text_tables: () => [table],
    })

    const user = userEvent.setup()
    const { container } = render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('native-table.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    const outlines = await screen.findByRole('group', { name: 'Text blocks' })
    expect(within(outlines).getByRole('button', { name: 'Quarterly Revenue' })).toBeInTheDocument()
    expect(container.querySelector('.table-overlay')).not.toBeNull()
    expect(container.querySelectorAll('.table-cell-guide')).toHaveLength(2)
  })

  test('F14-T1-4: App routeScanBlock routes invisibleText on scanEdit-eligible page to prepare_scan_edit', async () => {
    const doc = makeDocInfo({ id: 83, path: '/test/route-scan.pdf', title: 'route-scan.pdf', pages: makePages(1) })
    const invisibleBlock = makeTextBlock({
      id: 9,
      page: 0,
      revision: 1,
      editable: false,
      reasons: ['invisibleText'],
      text: 'Hidden OCR text',
      replaceRect: { x: 40, y: 60, w: 180, h: 20 },
    })

    installAppRouter(doc, {
      get_text_blocks: () => [invisibleBlock],
      ocr_pages: () => ({ pages: [{ page: 0, eligible: false }] }),
      scan_edit_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      prepare_scan_edit: () => ({
        preparationId: 'prep-route',
        lines: [makeScanLine({ id: 50, text: 'Re-recognized line' })],
      }),
    })

    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('route-scan.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    const blockBtn = await screen.findByRole('button', { name: 'Hidden OCR text' })
    await user.click(blockBtn)

    await waitFor(() => expect(callsOf('prepare_scan_edit')).toHaveLength(1))
    expect(callsOf('prepare_scan_edit')[0][1]).toMatchObject({ doc: 83, page: 0, languages: [] })
    expect(await screen.findByRole('button', { name: 'Re-recognized line' })).toBeInTheDocument()
    expect(callsOf('replace_unmapped_block')).toHaveLength(0)
  })

  test('F14-T1-5: App falls back to replace_unmapped_block for third-party invisibleText when scanEditPages is ineligible', async () => {
    const doc = makeDocInfo({ id: 84, path: '/test/third-party-ocr.pdf', title: 'third-party-ocr.pdf', pages: makePages(1) })
    const rect = { x: 40, y: 60, w: 180, h: 20 }
    const thirdPartyBlock = makeTextBlock({
      id: 11,
      page: 0,
      revision: 1,
      editable: false,
      reasons: ['invisibleText'],
      text: 'Third-party OCR',
      replaceRect: rect,
      scanPatch: rect,
    })

    installAppRouter(doc, {
      get_text_blocks: () => [thirdPartyBlock],
      ocr_pages: () => ({ pages: [{ page: 0, eligible: false }] }),
      scan_edit_pages: () => ({ pages: [{ page: 0, eligible: false }] }),
      preview_text_box: () => ({
        rect,
        overlaps: [],
        exceedsPage: false,
        overflowsFrame: false,
        notices: [],
      }),
      replace_unmapped_block: () => ({
        info: { ...doc, revision: 2, dirty: true, canUndo: true },
        notices: [],
      }),
    })

    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('third-party-ocr.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    await user.click(await screen.findByRole('button', { name: 'Third-party OCR' }))
    const field = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    expect(screen.getByRole('status')).toHaveTextContent('covers the highlighted area of the scan')

    await user.type(field, ' fixed')
    await user.click(screen.getByRole('button', { name: 'Done' }))

    await waitFor(() => expect(callsOf('replace_unmapped_block')).toHaveLength(1))
    expect(callsOf('replace_unmapped_block')[0][1]).toMatchObject({
      doc: 84,
      page: 0,
      block: 11,
      revision: 1,
    })
    expect(callsOf('prepare_scan_edit')).toHaveLength(0)
  })
})

describe('F14 Tier 2 — Stale guards, error eviction, disabled/null states, boundary clamping & toolbar visibility', () => {
  test('F14-T2-1: useTextBlocks and useTextTables drop responses with mismatched revision or page', async () => {
    const doc = makeDocInfo({ id: 90, revision: 3, pages: makePages(1) })
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === 'get_text_blocks') {
        return [
          makeTextBlock({ id: 1, page: 0, revision: 2 }), // stale revision
        ]
      }
      if (cmd === 'get_text_tables') {
        return [
          makeTextTable({ id: 2, page: 1, revision: 3 }), // mismatched page
        ]
      }
      return []
    })

    const onError = vi.fn()
    const { result: blocksHook } = renderHook(() => useTextBlocks(doc, 0, true, onError))
    const { result: tablesHook } = renderHook(() => useTextTables(doc, 0, true))

    await waitFor(() => expect(callsOf('get_text_blocks')).toHaveLength(1))
    await waitFor(() => expect(callsOf('get_text_tables')).toHaveLength(1))
    await act(async () => {
      await Promise.resolve()
    })

    expect(blocksHook.current.size).toBe(0)
    expect(tablesHook.current.size).toBe(0)
    expect(onError).not.toHaveBeenCalled()
  })

  test('F14-T2-2: useTextBlocks reports errors and evicts failed entry for retry; useTextTables ignores silently and evicts', async () => {
    const doc = makeDocInfo({ id: 91, revision: 1, pages: makePages(1) })
    let blockCalls = 0
    let tableCalls = 0
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === 'get_text_blocks') {
        blockCalls += 1
        if (blockCalls === 1) throw { kind: 'Pdfium', message: 'transient block error' }
        return [makeTextBlock({ id: 7, page: 0, revision: 1, text: 'Recovered block' })]
      }
      if (cmd === 'get_text_tables') {
        tableCalls += 1
        if (tableCalls === 1) throw new Error('transient table error')
        return [makeTextTable({ id: 8, page: 0, revision: 1 })]
      }
      return []
    })

    const onError = vi.fn()
    const { result: bResult, rerender: bRerender } = renderHook(
      ({ enabled }: { enabled: boolean }) => useTextBlocks(doc, 0, enabled, onError),
      { initialProps: { enabled: true } },
    )
    const { result: tResult, rerender: tRerender } = renderHook(
      ({ enabled }: { enabled: boolean }) => useTextTables(doc, 0, enabled),
      { initialProps: { enabled: true } },
    )

    await waitFor(() => expect(onError).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(tableCalls).toBe(1))
    expect(bResult.current.size).toBe(0)
    expect(tResult.current.size).toBe(0)

    // Toggle disabled -> enabled to trigger retry on evicted page 0
    bRerender({ enabled: false })
    tRerender({ enabled: false })
    bRerender({ enabled: true })
    tRerender({ enabled: true })

    await waitFor(() => expect(bResult.current.get(0)).toHaveLength(1))
    await waitFor(() => expect(tResult.current.get(0)).toHaveLength(1))
    expect(blockCalls).toBe(2)
    expect(tableCalls).toBe(2)
  })

  test('F14-T2-3: useTextBlocks and useTextTables issue 0 IPC calls when disabled or doc is null and invalidate on doc/revision change', async () => {
    const doc1 = makeDocInfo({ id: 92, revision: 1, pages: makePages(1) })
    const doc1Rev2 = { ...doc1, revision: 2 }
    const doc2 = makeDocInfo({ id: 93, revision: 1, pages: makePages(1) })

    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === 'get_text_blocks') return [makeTextBlock({ id: 1, page: 0, revision: 1 })]
      if (cmd === 'get_text_tables') return [makeTextTable({ id: 2, page: 0, revision: 1 })]
      return []
    })

    const onError = vi.fn()
    const { result: bHook, rerender: bRerender } = renderHook(
      ({ d, enabled }: { d: DocInfo | null; enabled: boolean }) => useTextBlocks(d, 0, enabled, onError),
      { initialProps: { d: null as DocInfo | null, enabled: true } },
    )
    const { result: tHook, rerender: tRerender } = renderHook(
      ({ d, enabled }: { d: DocInfo | null; enabled: boolean }) => useTextTables(d, 0, enabled),
      { initialProps: { d: doc1 as DocInfo | null, enabled: false } },
    )

    expect(invoke).not.toHaveBeenCalled()
    expect(bHook.current.size).toBe(0)
    expect(tHook.current.size).toBe(0)

    bRerender({ d: doc1, enabled: true })
    tRerender({ d: doc1, enabled: true })
    await waitFor(() => expect(bHook.current.size).toBe(1))
    await waitFor(() => expect(tHook.current.size).toBe(1))

    // Revision bump invalidates previous ${id}:${revision} cache and clears stale entries
    bRerender({ d: doc1Rev2, enabled: true })
    tRerender({ d: doc1Rev2, enabled: true })
    expect(bHook.current.size).toBe(0)
    expect(tHook.current.size).toBe(0)
    await waitFor(() => expect(callsOf('get_text_blocks')).toHaveLength(2))
    await waitFor(() => expect(callsOf('get_text_tables')).toHaveLength(2))

    // Doc ID change invalidates cache and fetches anew
    bRerender({ d: doc2, enabled: true })
    tRerender({ d: doc2, enabled: true })
    await waitFor(() => expect(callsOf('get_text_blocks')).toHaveLength(3))
    await waitFor(() => expect(callsOf('get_text_tables')).toHaveLength(3))
  })

  test('F14-T2-4: useTextBlocks and useTextTables clamp boundary pages (first, last, single-page)', async () => {
    const multiDoc = makeDocInfo({ id: 94, revision: 1, pages: makePages(4) })
    const singleDoc = makeDocInfo({ id: 95, revision: 1, pages: makePages(1) })

    vi.mocked(invoke).mockImplementation(async (cmd, args) => {
      const page = (args as { page: number }).page
      if (cmd === 'get_text_blocks') return [makeTextBlock({ id: page + 1, page, revision: 1 })]
      if (cmd === 'get_text_tables') return [makeTextTable({ id: page + 10, page, revision: 1 })]
      return []
    })

    const onError = vi.fn()
    const { rerender: bRerender } = renderHook(
      ({ d, page }: { d: DocInfo; page: number }) => useTextBlocks(d, page, true, onError),
      { initialProps: { d: multiDoc, page: 0 } },
    )
    const { rerender: tRerender } = renderHook(
      ({ d, page }: { d: DocInfo; page: number }) => useTextTables(d, page, true),
      { initialProps: { d: multiDoc, page: 0 } },
    )

    await waitFor(() => expect(callsOf('get_text_blocks')).toHaveLength(2))
    await waitFor(() => expect(callsOf('get_text_tables')).toHaveLength(2))
    expect(callsOf('get_text_blocks').map(([, a]) => (a as { page: number }).page)).toEqual([0, 1])
    expect(callsOf('get_text_tables').map(([, a]) => (a as { page: number }).page)).toEqual([0, 1])

    // Last page (3 of 4) fetches only missing page 2 (3 already? No, page 3 wasn't fetched yet -> [2, 3])
    bRerender({ d: multiDoc, page: 3 })
    tRerender({ d: multiDoc, page: 3 })
    await waitFor(() => expect(callsOf('get_text_blocks')).toHaveLength(4))
    await waitFor(() => expect(callsOf('get_text_tables')).toHaveLength(4))
    expect(callsOf('get_text_blocks').slice(2).map(([, a]) => (a as { page: number }).page)).toEqual([2, 3])
    expect(callsOf('get_text_tables').slice(2).map(([, a]) => (a as { page: number }).page)).toEqual([2, 3])

    // Single-page doc fetches [0] only
    bRerender({ d: singleDoc, page: 0 })
    tRerender({ d: singleDoc, page: 0 })
    await waitFor(() => expect(callsOf('get_text_blocks')).toHaveLength(5))
    await waitFor(() => expect(callsOf('get_text_tables')).toHaveLength(5))
    expect((callsOf('get_text_blocks')[4][1] as { page: number }).page).toBe(0)
    expect((callsOf('get_text_tables')[4][1] as { page: number }).page).toBe(0)
  })

  test('F14-T2-5: App hides OCR toolbar actions when ineligible and hides Edit scanned text while searchable runs', async () => {
    const nativeDoc = makeDocInfo({ id: 96, path: '/test/native.pdf', title: 'native.pdf', pages: makePages(1) })
    installAppRouter(nativeDoc, {
      ocr_pages: () => ({ pages: [{ page: 0, eligible: false }] }),
      scan_edit_pages: () => ({ pages: [{ page: 0, eligible: false }] }),
    })

    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('native.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    await waitFor(() => expect(callsOf('ocr_pages')).toHaveLength(1))
    expect(screen.queryByRole('button', { name: 'Make searchable…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Edit scanned text…' })).not.toBeInTheDocument()

    // Re-open scan-eligible doc: while prepare_searchable is in flight, Edit scanned text… is hidden
    cleanup()
    const scanDoc = makeDocInfo({ id: 97, path: '/test/scan-busy.pdf', title: 'scan-busy.pdf', pages: makePages(1) })
    const prepGate = deferred<{ preparationId: string; recognizedPages: number; skippedPages: number }>()
    installAppRouter(scanDoc, {
      ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      scan_edit_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      prepare_scan_edit: () => ({ preparationId: 'p97', lines: [makeScanLine()] }),
      prepare_searchable: () => prepGate.promise,
    })

    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('scan-busy.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))
    await screen.findByRole('group', { name: 'Recognized scan lines' })

    const makeBtn = screen.getByRole('button', { name: 'Make searchable…' })
    expect(screen.getByRole('button', { name: 'Edit scanned text…' })).toBeInTheDocument()

    await user.click(makeBtn)
    await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(1))
    expect(screen.queryByRole('button', { name: 'Edit scanned text…' })).not.toBeInTheDocument()

    await act(async () => {
      prepGate.resolve({ preparationId: '', recognizedPages: 0, skippedPages: 1 })
      await Promise.resolve()
    })
    expect(await screen.findByRole('button', { name: 'Edit scanned text…' })).toBeInTheDocument()
  })

  test.skipIf(!isPostM5())(
    'F14-POST-M5-1: App Editing mode issues single scan_eligibility IPC instead of ocr_pages + scan_edit_pages',
    async () => {
      const doc = makeDocInfo({ id: 98, path: '/test/dedup-m5.pdf', title: 'dedup-m5.pdf', pages: makePages(2) })
      installAppRouter(doc, {
        scan_eligibility: () => ({
          ocrPages: [0],
          scanEditPages: [0],
          availability: {
            available: true,
            platformSupported: true,
            osSupported: true,
            computeSupported: true,
            reason: null,
            detail: null,
          },
        }),
        prepare_scan_edit: () => ({ preparationId: 'p98', lines: [makeScanLine()] }),
      })

      const user = userEvent.setup()
      render(<App />)
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('dedup-m5.pdf')
      await user.click(screen.getByRole('radio', { name: 'Editing' }))

      await waitFor(() => expect(callsOf('scan_eligibility')).toHaveLength(1))
      expect(callsOf('scan_eligibility')[0][1]).toMatchObject({ doc: 98, revision: 1 })
      expect(callsOf('ocr_pages')).toHaveLength(0)
      expect(callsOf('scan_edit_pages')).toHaveLength(0)
      expect(await screen.findByRole('button', { name: 'Make searchable…' })).toBeInTheDocument()
      expect(screen.getByRole('button', { name: 'Edit scanned text…' })).toBeInTheDocument()
    },
  )
})
