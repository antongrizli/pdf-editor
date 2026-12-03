import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Channel, invoke } from '@tauri-apps/api/core'
import type { ComponentProps } from 'react'
import { afterEach, beforeEach, describe, expect, it, test, vi } from 'vitest'
import App from '../App'
import { resetStartupForTests } from '../api/startup'
import { tileBase } from '../api/tiles'
import type {
  CoreError,
  DocInfo,
  OcrPageInfo,
  OcrProgress,
  ScanEditLine,
  TextBlock,
  TextTable,
} from '../api/types'
import { CompareView } from '../compress/CompareView'
import PrintSheet from '../print/PrintSheet'
import { useTextBlocks } from '../textedit/useTextBlocks'
import { fitWidthZoom, layoutPages, pageAtOffset, pagePixelSize, PT_TO_CSS } from '../viewer/layout'
import PageView from '../viewer/PageView'
import Thumbnails from '../viewer/Thumbnails'
import {
  createInvokeRouter,
  installDomViewportMocks,
  installPointerMocks,
  installTauriInternalsMock,
  makeDocInfo,
  makePages,
  parseTileOrThumbSrc,
  type DocInfoWithPageRevisions,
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

function isPostM3(): boolean {
  const proc = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process
  return proc?.env?.E2E_POST_M3 === '1' || import.meta.env.E2E_POST_M3 === '1'
}

function isPostM5(): boolean {
  const proc = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process
  return proc?.env?.E2E_POST_M5 === '1' || import.meta.env.E2E_POST_M5 === '1'
}

type ParsedTile = Extract<NonNullable<ReturnType<typeof parseTileOrThumbSrc>>, { kind: 'tile' }>
type ParsedThumb = Extract<NonNullable<ReturnType<typeof parseTileOrThumbSrc>>, { kind: 'thumb' }>

const VISION_UNAVAILABLE = {
  available: false,
  platformSupported: true,
  osSupported: false,
  computeSupported: false,
  reason: 'osUnsupported',
  detail: 'Apple Vision requires macOS 13 or newer.',
} as const

const noop = () => {}

const thumbHandlers: Pick<
  ComponentProps<typeof Thumbnails>,
  'canEditPages' | 'onSelect' | 'onSelectionChange' | 'onMove' | 'onRotate' | 'onAdd' | 'onContextMenu' | 'onDelete'
> = {
  canEditPages: true,
  onSelect: noop,
  onSelectionChange: noop,
  onMove: noop,
  onRotate: noop,
  onAdd: noop,
  onContextMenu: noop,
  onDelete: noop,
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
  const { text = 'Editable paragraph', ...rest } = overrides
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
                family: 'Helvetica',
                cssFamily: 'Helvetica, sans-serif',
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
    text: '0l.12.2024',
    rect: { x: 25, y: 30, w: 140, h: 18 },
    frame: { x: 25, y: 30, w: 140, h: 18 },
    paper: [235, 228, 210],
    sizePt: 12,
    reason: null,
    ...overrides,
  }
}

function installAppRouter(doc: DocInfo, overrides: Record<string, InvokeHandler> = {}) {
  const router = createInvokeRouter({
    take_startup_path: () => null,
    choose_open_path: () => doc.path,
    open_document: () => doc,
    close_document: () => undefined,
    get_outline: () => [],
    get_signature_state: () => ({ kind: 'none' }),
    list_signatures: () => ({ signatures: [], warnings: [] }),
    form_info: () => ({ fields: 0, widgets: 0, xfa: false, hasSignatureFields: false }),
    list_font_families: () => ['Helvetica', 'Noto Sans'],
    list_annotations: () => [],
    list_page_images: () => [],
    list_page_objects: () => [],
    list_form_fields: () => [],
    get_signature_stamps: () => [],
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
  })

  vi.mocked(invoke).mockImplementation(async (command, args) =>
    await router(command, (Array.isArray(args) ? undefined : args) as Record<string, unknown> | undefined),
  )
}

function parseTileImgs(imgs: HTMLElement[]): ParsedTile[] {
  return imgs
    .map((img) => parseTileOrThumbSrc(img.getAttribute('src')))
    .filter((p): p is ParsedTile => p?.kind === 'tile')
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
  installPointerMocks()
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  viewport.restore()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  vi.clearAllMocks()
})

// ============================================================================
// Tier 3 Pairwise Combinations (UI)
// ============================================================================

describe('Tier 3 Pairwise Combinations — Rendering, Caching, Revisions, OCR & Degradation', () => {
  test('T3-UI-1 (F2 x F5 x F6): PageView + Thumbnails selective pageRevisions, multi-tile zoom & monotonic gen', () => {
    const doc1: DocInfoWithPageRevisions = makeDocInfo({
      id: 31,
      revision: 1,
      pages: makePages(6),
      pageRevisions: [1, 1, 1, 1, 1, 1],
    })

    const { rerender: rerenderPageView } = render(
      <PageView doc={doc1} zoom={2} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    const { rerender: rerenderThumbs } = render(
      <Thumbnails doc={doc1} currentPage={0} selected={[]} {...thumbHandlers} />,
    )

    const pageViewRoot = screen.getByTestId('pageview')
    const thumbRoot = screen.getByRole('listbox', { name: 'Page thumbnails' })

    const pvImgsBefore = within(pageViewRoot).getAllByRole('img')
    const pvTilesBefore = parseTileImgs(pvImgsBefore)
    // At zoom=2, 612pt * (96/72) * 2 = 1632px > WHOLE_PAGE_TILE_MAX_PX (1600), so tiles split.
    expect(pvTilesBefore.length).toBeGreaterThan(2)
    expect(pvTilesBefore.every((t) => t.gen !== null && t.gen >= 1)).toBe(true)
    const gen0 = pvTilesBefore[0].gen!

    // Viewport tiles (fetchpriority="high") must precede prefetch tiles (fetchpriority="low").
    const priorities = pvImgsBefore.map((img) => img.getAttribute('fetchpriority'))
    const lastHigh = priorities.lastIndexOf('high')
    const firstLow = priorities.indexOf('low')
    expect(lastHigh).toBeGreaterThanOrEqual(0)
    if (firstLow !== -1) {
      expect(firstLow).toBeGreaterThan(lastHigh)
    }

    const pvP0Before = pvImgsBefore.filter(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 0,
    )
    const thumbImgsBefore = within(thumbRoot).getAllByRole('img')
    const thumbP0Before = thumbImgsBefore.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 0,
    )
    const thumbP1Before = thumbImgsBefore.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 1,
    )
    const thumbP2Before = thumbImgsBefore.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 2,
    )
    expect(pvP0Before.length).toBeGreaterThan(0)
    expect(thumbP0Before).toBeDefined()
    expect(thumbP1Before).toBeDefined()
    expect(thumbP2Before).toBeDefined()

    // Bump only page 1 revision.
    const doc2: DocInfoWithPageRevisions = {
      ...doc1,
      revision: 2,
      pageRevisions: [1, 2, 1, 1, 1, 1],
    }
    rerenderPageView(<PageView doc={doc2} zoom={2} hits={[]} activeHit={0} onPageChange={noop} />)
    rerenderThumbs(<Thumbnails doc={doc2} currentPage={0} selected={[]} {...thumbHandlers} />)

    const pvImgsAfter = within(pageViewRoot).getAllByRole('img')
    const pvP0After = pvImgsAfter.filter(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 0,
    )
    expect(pvP0After).toHaveLength(pvP0Before.length)
    pvP0Before.forEach((node, idx) => {
      expect(pvP0After[idx]).toBe(node)
      expect(parseTileOrThumbSrc(pvP0After[idx].getAttribute('src'))?.rev).toBe(1)
    })

    const thumbImgsAfter = within(thumbRoot).getAllByRole('img')
    const thumbP0After = thumbImgsAfter.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 0,
    )
    const thumbP1After = thumbImgsAfter.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 1,
    )
    const thumbP2After = thumbImgsAfter.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === 2,
    )
    expect(thumbP0After).toBe(thumbP0Before)
    expect(thumbP2After).toBe(thumbP2Before)
    expect(thumbP1After).not.toBe(thumbP1Before)
    expect(parseTileOrThumbSrc(thumbP0After?.getAttribute('src') ?? null)?.rev).toBe(1)
    expect(parseTileOrThumbSrc(thumbP1After?.getAttribute('src') ?? null)?.rev).toBe(2)
    expect(parseTileOrThumbSrc(thumbP2After?.getAttribute('src') ?? null)?.rev).toBe(1)

    // Sequence zoom 2 -> 4 -> 1 and verify monotonic gen + collapse to whole-page tile at zoom=1.
    rerenderPageView(<PageView doc={doc2} zoom={4} hits={[]} activeHit={0} onPageChange={noop} />)
    const tilesZoom4 = parseTileImgs(within(pageViewRoot).getAllByRole('img'))
    expect(tilesZoom4.length).toBeGreaterThan(0)
    const gen4 = tilesZoom4[0].gen!
    expect(gen4).toBeGreaterThan(gen0)

    rerenderPageView(<PageView doc={doc2} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />)
    const tilesZoom1 = parseTileImgs(within(pageViewRoot).getAllByRole('img'))
    expect(tilesZoom1.length).toBeGreaterThan(0)
    expect(tilesZoom1[0].gen!).toBeGreaterThan(gen4)
    const p0TilesZoom1 = tilesZoom1.filter((t) => t.page === 0)
    expect(p0TilesZoom1).toHaveLength(1)
    expect(p0TilesZoom1[0]).toMatchObject({ x: 0, y: 0, w: 816, h: 1056 })
  })

  test('T3-UI-2 (F4 x F5 x F6): CompareView + PrintSheet cross-view revision isolation, pan/scroll & tileBase', () => {
    expect(tileBase('Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)')).toBe('pdftile://localhost')
    expect(tileBase('Mozilla/5.0 (Windows NT 10.0; Win64; x64)')).toBe('http://pdftile.localhost')

    const original1: DocInfoWithPageRevisions = makeDocInfo({
      id: 41,
      revision: 3,
      pages: makePages(2),
      pageRevisions: [3, 1],
    })
    const compressed: DocInfoWithPageRevisions = makeDocInfo({
      id: 42,
      revision: 1,
      pages: makePages(2),
      pageRevisions: [1, 1],
    })

    const { rerender: rerenderCompare } = render(
      <CompareView original={original1} compressed={compressed} zoom={4} page={0} onPage={noop} />,
    )

    const scroller = screen.getByRole('region', { name: 'Page comparison' })
    scroller.scrollLeft = 900
    scroller.scrollTop = 900
    fireEvent.scroll(scroller)

    const origRegion = screen.getByRole('region', { name: 'Original' })
    const compRegion = screen.getByRole('region', { name: 'Compressed' })
    const origTiles = parseTileImgs(within(origRegion).getAllByRole('img'))
    const compTiles = parseTileImgs(within(compRegion).getAllByRole('img'))

    expect(origTiles.some((t) => t.x >= 512 && t.y >= 512)).toBe(true)
    expect(compTiles.some((t) => t.x >= 512 && t.y >= 512)).toBe(true)
    expect(origTiles.every((t) => t.rev === 3)).toBe(true)
    expect(compTiles.every((t) => t.rev === 1)).toBe(true)

    const original2: DocInfoWithPageRevisions = {
      ...original1,
      revision: 4,
      pageRevisions: [3, 2],
    }
    const onPage = vi.fn()
    rerenderCompare(
      <CompareView original={original2} compressed={compressed} zoom={4} page={0} onPage={onPage} />,
    )
    fireEvent.click(screen.getByRole('button', { name: 'Next page' }))
    expect(onPage).toHaveBeenCalledWith(1)

    rerenderCompare(
      <CompareView original={original2} compressed={compressed} zoom={4} page={1} onPage={onPage} />,
    )
    const origP1Tiles = parseTileImgs(within(origRegion).getAllByRole('img'))
    const compP1Tiles = parseTileImgs(within(compRegion).getAllByRole('img'))
    expect(origP1Tiles.every((t) => t.page === 1 && t.rev === 2)).toBe(true)
    expect(compP1Tiles.every((t) => t.page === 1 && t.rev === 1)).toBe(true)

    const onReady = vi.fn()
    const onPageError = vi.fn()
    const { container } = render(
      <PrintSheet doc={original2} onReady={onReady} onPageError={onPageError} />,
    )
    const printImgs = [...container.querySelectorAll('img')]
    expect(printImgs).toHaveLength(2)
    const p0Print = parseTileOrThumbSrc(printImgs[0].getAttribute('src'))
    const p1Print = parseTileOrThumbSrc(printImgs[1].getAttribute('src'))
    expect(p0Print).toMatchObject({ kind: 'tile', doc: 41, page: 0, x: 0, y: 0, ext: 'png', rev: 3 })
    expect(p1Print).toMatchObject({ kind: 'tile', doc: 41, page: 1, x: 0, y: 0, ext: 'png', rev: 2 })

    fireEvent.load(printImgs[0])
    expect(onReady).not.toHaveBeenCalled()
    fireEvent.load(printImgs[1])
    expect(onReady).toHaveBeenCalledOnce()
    expect(onPageError).not.toHaveBeenCalled()
  })

  test('T3-UI-3 (F5 x F6 x F14): App move_pages reorder invalidates useTextBlocks/useTextTables cache & Undo restores', async () => {
    const doc1 = makeDocInfo({ id: 51, path: '/test/reorder.pdf', title: 'reorder.pdf', revision: 1, pages: makePages(4) })
    const doc2: DocInfo = { ...doc1, revision: 2, dirty: true, canUndo: true }
    const doc3: DocInfo = { ...doc1, revision: 3, dirty: false, canUndo: false, canRedo: true }
    let currentDoc = doc1

    installAppRouter(doc1, {
      open_document: () => currentDoc,
      get_text_blocks: (args) => {
        const page = (args as { page: number }).page
        return [makeTextBlock({ id: page + 1, page, revision: currentDoc.revision, text: `Block r${currentDoc.revision} p${page}` })]
      },
      get_text_tables: (args) => {
        const page = (args as { page: number }).page
        return [makeTextTable({ id: 100 + page, page, revision: currentDoc.revision })]
      },
      move_pages: () => {
        currentDoc = doc2
        return doc2
      },
      undo: () => {
        currentDoc = doc3
        return doc3
      },
    })

    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('reorder.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    await waitFor(() => expect(callsOf('get_text_blocks').length).toBeGreaterThanOrEqual(2))
    await waitFor(() => expect(callsOf('get_text_tables').length).toBeGreaterThanOrEqual(2))
    const initialBlockPages = callsOf('get_text_blocks').map(([, a]) => (a as { page: number }).page)
    expect(initialBlockPages).toEqual([0, 1])

    const nav = screen.getByRole('listbox', { name: 'Page thumbnails' })
    const options = within(nav).getAllByRole('option')
    nav.getBoundingClientRect = () => new DOMRect(0, 0, 180, 800)
    options.forEach((opt, idx) => {
      opt.getBoundingClientRect = () => new DOMRect(0, idx * 100, 160, 100)
    })
    vi.spyOn(document, 'elementFromPoint').mockImplementation((_x, y) => {
      const idx = Math.min(options.length - 1, Math.max(0, Math.floor(y / 100)))
      return options[idx] ?? null
    })

    // Drag page 0 to bottom half of page 2 (y=270 => dropBefore=3 => to=2).
    fireEvent.pointerDown(options[0], { button: 0, pointerId: 1, clientX: 50, clientY: 50 })
    fireEvent.pointerMove(nav, { pointerId: 1, clientX: 50, clientY: 270 })
    expect(nav).toHaveClass('thumb-dragging')
    fireEvent.pointerUp(nav, { pointerId: 1, clientX: 50, clientY: 270 })

    await waitFor(() => expect(callsOf('move_pages')).toHaveLength(1))
    expect(callsOf('move_pages')[0][1]).toEqual({ doc: 51, pages: [0], to: 2 })

    // Cache invalidation: revision 2 triggers fresh get_text_blocks & get_text_tables.
    await screen.findByRole('button', { name: 'Block r2 p0' })
    expect(callsOf('get_text_blocks').length).toBeGreaterThanOrEqual(4)
    expect(callsOf('get_text_tables').length).toBeGreaterThanOrEqual(4)

    await user.click(screen.getByRole('button', { name: 'Undo' }))
    await waitFor(() => expect(callsOf('undo')).toHaveLength(1))
    await screen.findByRole('button', { name: 'Block r3 p0' })
  })

  test('T3-UI-4 (F10 x F11 x F14): App SearchablePanel Channel<OcrProgress>, accurate default & shared cancellation', async () => {
    const doc1 = makeDocInfo({ id: 52, path: '/test/scan-cancel.pdf', title: 'scan-cancel.pdf', revision: 1, pages: makePages(3) })
    const doc2: DocInfo = { ...doc1, revision: 2, dirty: true, canUndo: true }
    const scanAutoGate = deferred<{ preparationId: string; lines: ScanEditLine[] }>()
    const searchableGate = deferred<{ preparationId: string; recognizedPages: number; skippedPages: number }>()
    let searchableChannel: Channel<OcrProgress> | undefined
    let currentDoc = doc1

    installAppRouter(doc1, {
      open_document: () => currentDoc,
      ocr_pages: () => ({
        pages: currentDoc.revision === 1
          ? [{ page: 0, eligible: true }, { page: 1, eligible: true }, { page: 2, eligible: true }]
          : [{ page: 0, eligible: false }, { page: 1, eligible: false }, { page: 2, eligible: false }],
      }),
      scan_edit_pages: () => ({
        pages: [{ page: 0, eligible: true }, { page: 1, eligible: true }, { page: 2, eligible: true }],
      }),
      prepare_scan_edit: () => scanAutoGate.promise,
      prepare_searchable: (args) => {
        searchableChannel = extractChannel(args)
        return searchableGate.promise
      },
      commit_searchable: () => {
        currentDoc = doc2
        return doc2
      },
    })

    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('scan-cancel.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    // recognizeOnEdit auto-starts prepare_scan_edit on page 0.
    await waitFor(() => expect(callsOf('prepare_scan_edit')).toHaveLength(1))

    // Trigger Make searchable… in EditToolbar while prepare_scan_edit is pending.
    const editToolbar = screen.getByRole('toolbar', { name: 'Edit' })
    await user.click(within(editToolbar).getByRole('button', { name: 'Make searchable…' }))

    await waitFor(() => expect(callsOf('cancel_searchable')).toHaveLength(1))
    await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(1))
    expect(callsOf('prepare_searchable')[0][1]).toMatchObject({
      doc: 52,
      revision: 1,
      pages: [0],
      languages: [],
    })
    expect((callsOf('prepare_searchable')[0][1] as Record<string, unknown>).options).toBeUndefined()
    expect(searchableChannel).toBeDefined()

    const panel = await screen.findByRole('region', { name: 'Searchable PDF' })
    act(() => {
      tauri.sendChannel(searchableChannel!, 0, { stage: 'waiting', completed: 0, total: 3, page: null })
    })
    expect(within(panel).getByRole('status')).toHaveTextContent('Waiting for the previous OCR request to finish…')

    act(() => {
      tauri.sendChannel(searchableChannel!, 1, { stage: 'rasterizing', completed: 0, total: 3, page: 0 })
    })
    expect(within(panel).getByRole('status')).toHaveTextContent('Preparing page 1 (1 of 3)…')

    act(() => {
      tauri.sendChannel(searchableChannel!, 2, { stage: 'recognizing', completed: 1, total: 3, page: 1 })
    })
    expect(within(panel).getByRole('status')).toHaveTextContent('Recognizing page 2 (2 of 3)…')

    act(() => {
      tauri.sendChannel(searchableChannel!, 3, { stage: 'prepared', completed: 3, total: 3, page: null })
    })
    expect(within(panel).getByRole('status')).toHaveTextContent('Recognition complete.')

    await act(async () => {
      searchableGate.resolve({ preparationId: 'prep-t3-4', recognizedPages: 1, skippedPages: 0 })
      scanAutoGate.resolve({ preparationId: '', lines: [] })
      await Promise.resolve()
    })

    await waitFor(() => expect(callsOf('commit_searchable')).toHaveLength(1))
    expect(within(panel).getByRole('status')).toHaveTextContent('Made 1 page searchable.')
    expect(await within(editToolbar).findByRole('button', { name: 'Edit scanned text…' })).toBeEnabled()
  })

  test('T3-UI-5 (F7 x F10 x F12): App patterned background reconstruction, ScanRecognitionRetry two-pass pick, commit & Undo', async () => {
    const doc1 = makeDocInfo({ id: 53, path: '/test/reconstruct.pdf', title: 'reconstruct.pdf', revision: 1, pages: makePages(1) })
    const doc2: DocInfo = { ...doc1, revision: 2, dirty: true, canUndo: true }
    const doc3: DocInfo = { ...doc1, revision: 3, dirty: false, canUndo: false, canRedo: true }
    const line = makeScanLine({ id: 9, text: '0l.12.2024', paper: null, reconstructBackground: true })
    const reconstructGate = deferred<ArrayBuffer>()
    let currentDoc = doc1

    installAppRouter(doc1, {
      open_document: () => currentDoc,
      ocr_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      scan_edit_pages: () => ({ pages: [{ page: 0, eligible: true }] }),
      prepare_scan_edit: () => ({ preparationId: 'prep-reconstruct', lines: [line] }),
      reconstruct_scan_edit: () => reconstructGate.promise,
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
      commit_scan_edit: () => {
        currentDoc = doc2
        return { info: doc2, notices: [] }
      },
      undo: () => {
        currentDoc = doc3
        return doc3
      },
    })

    const user = userEvent.setup()
    const { container } = render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('reconstruct.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    const linesGroup = await screen.findByRole('group', { name: 'Recognized scan lines' })
    await user.click(within(linesGroup).getByRole('button', { name: '0l.12.2024' }))

    expect(await screen.findByText('Reconstructing the scan background on this Mac…')).toBeInTheDocument()
    await act(async () => {
      reconstructGate.resolve(new Uint8Array([137, 80, 78, 71]).buffer)
      await Promise.resolve()
    })

    expect(await screen.findByText('Previewing the reconstructed background.')).toBeInTheDocument()
    const patch = container.querySelector<HTMLElement>('.ocr-scan-patch')
    expect(patch).not.toBeNull()
    expect(patch?.style.backgroundImage).toContain('data:image/png;base64,')

    await user.click(screen.getByRole('button', { name: 'Retry Recognition' }))
    await user.click(await screen.findByRole('button', { name: 'Adjusted contrast 01.12.2024' }))
    expect(container.querySelector('.tiptap')).toHaveTextContent('01.12.2024')

    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(callsOf('commit_scan_edit')).toHaveLength(1))
    expect(JSON.stringify(callsOf('commit_scan_edit')[0][1])).toContain('01.12.2024')

    await user.click(screen.getByRole('button', { name: 'Undo' }))
    await waitFor(() => expect(callsOf('undo')).toHaveLength(1))
  })

  test('T3-UI-6 (F10 x F15 x F16): App OCR rejection + invisibleText->canReplace fallback + ConversionDialog error + intact Rotate', async () => {
    const doc1 = makeDocInfo({ id: 54, path: '/test/degraded-combo.pdf', title: 'degraded-combo.pdf', revision: 1, pages: makePages(2) })
    const doc2: DocInfo = { ...doc1, revision: 2, dirty: true, canUndo: true }
    const doc3: DocInfo = { ...doc2, revision: 3, dirty: true, canUndo: true }
    const replaceRect = { x: 40, y: 60, w: 180, h: 20 }
    const invisibleBlock = makeTextBlock({
      id: 15,
      page: 0,
      revision: 1,
      editable: false,
      reasons: ['invisibleText'],
      text: 'Third-party hidden text',
      replaceRect,
      scanPatch: replaceRect,
    })
    let currentDoc = doc1

    installAppRouter(doc1, {
      open_document: () => currentDoc,
      ocr_pages: async () => {
        throw { kind: 'Pdfium', message: 'Vision unavailable' } satisfies CoreError
      },
      scan_edit_pages: async () => {
        throw { kind: 'Pdfium', message: 'Vision unavailable' } satisfies CoreError
      },
      get_text_blocks: () => [invisibleBlock],
      preview_text_box: () => ({ rect: replaceRect, overlaps: [], exceedsPage: false, overflowsFrame: false, notices: [] }),
      replace_unmapped_block: () => {
        currentDoc = doc2
        return { info: doc2, notices: [] }
      },
      prepare_markdown: async () => {
        throw { kind: 'Pdfium', message: 'OCR unavailable for markdown conversion' } satisfies CoreError
      },
      rotate_pages: () => {
        currentDoc = doc3
        return doc3
      },
    })

    const user = userEvent.setup()
    render(<App />)
    await user.click(screen.getByRole('button', { name: 'Open' }))
    await screen.findByTitle('degraded-combo.pdf')
    await user.click(screen.getByRole('radio', { name: 'Editing' }))

    await waitFor(() => expect(callsOf('ocr_pages')).toHaveLength(1))
    await waitFor(() => expect(callsOf('scan_edit_pages')).toHaveLength(1))
    expect(callsOf('prepare_scan_edit')).toHaveLength(0)
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()

    // Fallback: invisibleText with replaceRect commits via replace_unmapped_block.
    await user.click(await screen.findByRole('button', { name: 'Third-party hidden text' }))
    const editor = await screen.findByRole('textbox', { name: 'Edit PDF text' })
    await user.type(editor, ' edited')
    await user.click(screen.getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(callsOf('replace_unmapped_block')).toHaveLength(1))

    // ConversionDialog surfaces CoreError cleanly and closes without blocking Pages rotation.
    const tools = screen.getByRole('tablist', { name: 'Tools' })
    await user.click(within(tools).getByRole('tab', { name: 'File' }))
    await user.click(screen.getByRole('button', { name: 'Convert document…' }))
    const dialog = await screen.findByRole('dialog', { name: 'Convert document' })
    await user.click(within(dialog).getByRole('button', { name: 'Edit Markdown' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent(
      'The PDF engine reported a problem: OCR unavailable for markdown conversion',
    )
    await user.click(within(dialog).getByRole('button', { name: 'Close' }))
    expect(screen.queryByRole('dialog', { name: 'Convert document' })).not.toBeInTheDocument()

    await user.click(within(tools).getByRole('tab', { name: 'Pages' }))
    await user.click(screen.getByRole('button', { name: 'Rotate Right' }))
    await waitFor(() => expect(callsOf('rotate_pages')).toHaveLength(1))
  })

  test('T3-UI-7 (F5 x F6 x F14): 200-page Thumbnails virtualization + selective pageRevisions + useTextBlocks boundary clamping', async () => {
    viewport.setViewport(200, 600)
    const doc200: DocInfoWithPageRevisions = makeDocInfo({
      id: 200,
      revision: 1,
      pages: makePages(200),
      pageRevisions: Array(200).fill(1),
    })

    const { rerender } = render(
      <Thumbnails doc={doc200} currentPage={0} selected={[]} {...thumbHandlers} />,
    )
    const nav = screen.getByRole('listbox', { name: 'Page thumbnails' })
    expect(nav).toHaveAttribute('data-count', '200')
    const initialImgs = within(nav).getAllByRole('img')
    expect(initialImgs.length).toBeGreaterThan(0)
    expect(initialImgs.length).toBeLessThan(30)

    nav.scrollTop = 12000
    fireEvent.scroll(nav)
    const scrolledImgs = within(nav).getAllByRole('img')
    expect(scrolledImgs.length).toBeLessThan(30)
    const scrolledPages = scrolledImgs
      .map((img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page ?? -1)
    expect(scrolledPages.some((p) => p > 40)).toBe(true)

    const targetPage = scrolledPages.find((p) => p > 40)!
    const neighborPage = scrolledPages.find((p) => p !== targetPage && p > 40)!
    const targetImgBefore = scrolledImgs.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === targetPage,
    )
    const neighborImgBefore = scrolledImgs.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === neighborPage,
    )

    const updatedRevs = Array(200).fill(1)
    updatedRevs[targetPage] = 2
    const doc200Rev2: DocInfoWithPageRevisions = {
      ...doc200,
      revision: 2,
      pageRevisions: updatedRevs,
    }
    rerender(<Thumbnails doc={doc200Rev2} currentPage={0} selected={[]} {...thumbHandlers} />)

    const afterImgs = within(nav).getAllByRole('img')
    const targetImgAfter = afterImgs.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === targetPage,
    )
    const neighborImgAfter = afterImgs.find(
      (img) => parseTileOrThumbSrc(img.getAttribute('src'))?.page === neighborPage,
    )
    expect(parseTileOrThumbSrc(targetImgAfter?.getAttribute('src') ?? null)?.rev).toBe(2)
    expect(parseTileOrThumbSrc(neighborImgAfter?.getAttribute('src') ?? null)?.rev).toBe(1)
    expect(targetImgAfter).not.toBe(targetImgBefore)
    expect(neighborImgAfter).toBe(neighborImgBefore)

    // Pair with useTextBlocks boundary clamping on the 200-page document.
    vi.mocked(invoke).mockImplementation(async (cmd, args) => {
      if (cmd === 'get_text_blocks') {
        const page = (args as { page: number }).page
        return [makeTextBlock({ id: page + 1, page, revision: 1 })]
      }
      return []
    })

    const { rerender: rerenderBlocks } = renderHook(
      ({ page }: { page: number }) => useTextBlocks(doc200, page, true, noop),
      { initialProps: { page: 0 } },
    )
    await waitFor(() => expect(callsOf('get_text_blocks')).toHaveLength(2))
    expect(callsOf('get_text_blocks').map(([, a]) => (a as { page: number }).page)).toEqual([0, 1])

    rerenderBlocks({ page: 199 })
    await waitFor(() => expect(callsOf('get_text_blocks')).toHaveLength(4))
    expect(callsOf('get_text_blocks').slice(2).map(([, a]) => (a as { page: number }).page)).toEqual([198, 199])
  })

  test('T3-UI-8 (F2 x F4 x F5): PageView zoom-center preservation, fast-scroll 90ms settle, search hit jump & fitWidthZoom', () => {
    vi.useFakeTimers()
    const doc = makeDocInfo({ id: 55, revision: 1, pages: makePages(8) })
    const fitZoom = fitWidthZoom(doc.pages, 1200)
    expect(fitZoom).toBeCloseTo((1200 - 32) / (612 * PT_TO_CSS), 3)

    const { rerender } = render(
      <PageView doc={doc} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
    )
    const pv = screen.getByTestId('pageview')
    const boxes1 = layoutPages(doc.pages, 1, 1200)
    pv.scrollTop = boxes1[1].top + boxes1[1].height * 0.4 - 400
    fireEvent.scroll(pv)

    rerender(<PageView doc={doc} zoom={0.5} hits={[]} activeHit={0} onPageChange={noop} />)
    const boxesHalf = layoutPages(doc.pages, 0.5, 1200)
    const centerHalf = pv.scrollTop + 400
    expect(pageAtOffset(boxesHalf, centerHalf)).toBe(1)
    expect((centerHalf - boxesHalf[1].top) / boxesHalf[1].height).toBeCloseTo(0.4, 2)

    // Fast-scroll to page 7: deferred during 90ms settle, committed after 100ms with higher gen.
    const genBeforeFastScroll = parseTileImgs(within(pv).getAllByRole('img'))[0].gen!
    pv.scrollTop = boxesHalf[7].top
    fireEvent.scroll(pv)

    act(() => {
      vi.advanceTimersByTime(20)
    })
    expect(parseTileImgs(within(pv).getAllByRole('img')).map((t) => t.page)).not.toContain(7)

    act(() => {
      vi.advanceTimersByTime(100)
    })
    const settledTiles = parseTileImgs(within(pv).getAllByRole('img'))
    expect(settledTiles.map((t) => t.page)).toContain(7)
    const genAfterFastScroll = settledTiles[0].gen!
    expect(genAfterFastScroll).toBeGreaterThan(genBeforeFastScroll)

    // Active search hit jump commits immediately without waiting 90ms.
    rerender(
      <PageView
        doc={doc}
        zoom={1}
        hits={[{ page: 5, rects: [{ x: 72, y: 120, w: 80, h: 16 }] }]}
        activeHit={0}
        onPageChange={noop}
      />,
    )
    expect(parseTileImgs(within(pv).getAllByRole('img')).map((t) => t.page)).toContain(5)
    expect(screen.getByTestId('hit-0-0')).toBeInTheDocument()
  })
})

// ============================================================================
// Post-M3 Strict Contract (already landed M3)
// ============================================================================

describe('Tier 3 Post-M3 Strict Contract (E2E_POST_M3=1)', () => {
  it.skipIf(!isPostM3())(
    'T3-M3-1 (F2 x F5 x F6): Whole-page tile at zoom=1 -> split tiles at zoom=4, monotonic gen, viewport-first & selective pageRevisions',
    () => {
      const doc1: DocInfoWithPageRevisions = makeDocInfo({
        id: 60,
        revision: 1,
        pages: makePages(3),
        pageRevisions: [1, 1, 1],
      })
      const { rerender: rerenderPV } = render(
        <PageView doc={doc1} zoom={1} hits={[]} activeHit={0} onPageChange={noop} />,
      )
      const { rerender: rerenderTh } = render(
        <Thumbnails doc={doc1} currentPage={0} selected={[]} {...thumbHandlers} />,
      )

      const pv = screen.getByTestId('pageview')
      const zoom1Tiles = parseTileImgs(within(pv).getAllByRole('img'))
      const p0Zoom1 = zoom1Tiles.filter((t) => t.page === 0)
      expect(p0Zoom1).toHaveLength(1)
      const { pxW, pxH } = pagePixelSize(doc1.pages[0], p0Zoom1[0].scaleMilli)
      expect(p0Zoom1[0]).toMatchObject({ x: 0, y: 0, w: pxW, h: pxH })
      const gen1 = p0Zoom1[0].gen!
      expect(gen1).toBeGreaterThanOrEqual(1)

      const thumbRoot = screen.getByRole('listbox', { name: 'Page thumbnails' })
      const thP0Before = within(thumbRoot)
        .getAllByRole('img')
        .find((i) => (parseTileOrThumbSrc(i.getAttribute('src')) as ParsedThumb | null)?.page === 0)

      const doc2: DocInfoWithPageRevisions = { ...doc1, revision: 2, pageRevisions: [1, 2, 1] }
      rerenderTh(<Thumbnails doc={doc2} currentPage={0} selected={[]} {...thumbHandlers} />)
      const thP0After = within(thumbRoot)
        .getAllByRole('img')
        .find((i) => (parseTileOrThumbSrc(i.getAttribute('src')) as ParsedThumb | null)?.page === 0)
      const thP1After = within(thumbRoot)
        .getAllByRole('img')
        .find((i) => (parseTileOrThumbSrc(i.getAttribute('src')) as ParsedThumb | null)?.page === 1)
      expect(thP0After).toBe(thP0Before)
      expect(parseTileOrThumbSrc(thP1After?.getAttribute('src') ?? null)?.rev).toBe(2)

      rerenderPV(<PageView doc={doc2} zoom={4} hits={[]} activeHit={0} onPageChange={noop} />)
      const pvImgs4 = within(pv).getAllByRole('img')
      const zoom4Tiles = parseTileImgs(pvImgs4)
      expect(zoom4Tiles.length).toBeGreaterThan(1)
      expect(zoom4Tiles[0].gen!).toBeGreaterThan(gen1)
      const prios = pvImgs4.map((img) => img.getAttribute('fetchpriority'))
      const lastHigh = prios.lastIndexOf('high')
      const firstLow = prios.indexOf('low')
      expect(lastHigh).toBeGreaterThanOrEqual(0)
      if (firstLow !== -1) expect(firstLow).toBeGreaterThan(lastHigh)
    },
  )
})

// ============================================================================
// Post-M5 Strict Contracts (gated via E2E_POST_M5=1 until M5 lands)
// ============================================================================

describe('Tier 3 Post-M5 Strict Contracts (E2E_POST_M5=1)', () => {
  it.skipIf(!isPostM5())(
    'T3-M5-1 (F14 x F15 x F16): scan_eligibility single-IPC dedup with ocr_availability false disables OCR & preserves Text Box + invisibleText replace + Rotate',
    async () => {
      const doc1 = makeDocInfo({ id: 70, path: '/test/m5-t3-degraded.pdf', title: 'm5-t3-degraded.pdf', pages: makePages(2) })
      const replaceRect = { x: 40, y: 60, w: 180, h: 20 }
      const invisibleBlock = makeTextBlock({
        id: 71,
        editable: false,
        reasons: ['invisibleText'],
        text: 'Hidden M5 text',
        replaceRect,
        scanPatch: replaceRect,
      })

      installAppRouter(doc1, {
        ocr_availability: () => VISION_UNAVAILABLE,
        scan_eligibility: () => ({ ocrPages: [0], scanEditPages: [0], availability: VISION_UNAVAILABLE }),
        get_text_blocks: () => [invisibleBlock],
        preview_text_box: () => ({ rect: replaceRect, overlaps: [], exceedsPage: false, overflowsFrame: false, notices: [] }),
        replace_unmapped_block: () => ({ info: { ...doc1, revision: 2, dirty: true, canUndo: true }, notices: [] }),
        rotate_pages: () => ({ ...doc1, revision: 3, dirty: true, canUndo: true }),
      })

      const user = userEvent.setup()
      render(<App />)
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('m5-t3-degraded.pdf')
      await user.click(screen.getByRole('radio', { name: 'Editing' }))

      await waitFor(() => expect(callsOf('scan_eligibility')).toHaveLength(1))
      expect(callsOf('ocr_pages')).toHaveLength(0)
      expect(callsOf('scan_edit_pages')).toHaveLength(0)

      const editToolbar = screen.getByRole('toolbar', { name: 'Edit' })
      expect(await within(editToolbar).findByRole('button', { name: 'Make searchable…' })).toBeDisabled()
      expect(await within(editToolbar).findByRole('button', { name: 'Edit scanned text…' })).toBeDisabled()

      await user.click(await screen.findByRole('button', { name: 'Hidden M5 text' }))
      const editor = await screen.findByRole('textbox', { name: 'Edit PDF text' })
      await user.type(editor, ' updated')
      await user.click(screen.getByRole('button', { name: 'Done' }))
      await waitFor(() => expect(callsOf('replace_unmapped_block')).toHaveLength(1))

      const tools = screen.getByRole('tablist', { name: 'Tools' })
      await user.click(within(tools).getByRole('tab', { name: 'Pages' }))
      await user.click(screen.getByRole('button', { name: 'Rotate Right' }))
      await waitFor(() => expect(callsOf('rotate_pages')).toHaveLength(1))
    },
  )

  it.skipIf(!isPostM5())(
    'T3-M5-2 (F11 x F10): SearchablePanel opt-in Fast toggle sends fast option + streams Channel<OcrProgress> + restores Accurate default',
    async () => {
      const doc = makeDocInfo({ id: 72, path: '/test/m5-fast.pdf', title: 'm5-fast.pdf', pages: makePages(2) })
      let latestChannel: Channel<OcrProgress> | undefined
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
        prepare_searchable: (args) => {
          latestChannel = extractChannel(args)
          return { preparationId: 'prep-m5-fast', recognizedPages: 1, skippedPages: 0 }
        },
        commit_searchable: () => ({ ...doc, revision: 2, dirty: true, canUndo: true }),
      })

      const user = userEvent.setup()
      render(<App />)
      await user.click(screen.getByRole('button', { name: 'Open' }))
      await screen.findByTitle('m5-fast.pdf')
      await user.click(screen.getByRole('radio', { name: 'Editing' }))

      const banner = await screen.findByRole('region', { name: 'Scanned page' })
      await user.click(within(banner).getByRole('button', { name: 'Make searchable…' }))
      await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(1))

      const panel = await screen.findByRole('region', { name: 'Searchable PDF' })
      const fastToggle = within(panel).queryByRole('checkbox', { name: /fast/i })
        ?? within(panel).queryByRole('radio', { name: /fast/i })
      expect(fastToggle).not.toBeNull()
      if (fastToggle) await user.click(fastToggle)

      await waitFor(() => expect(within(panel).getByRole('button', { name: 'Make searchable' })).toBeEnabled())
      await user.click(within(panel).getByRole('button', { name: 'Make searchable' }))
      await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(2))
      expect(JSON.stringify(callsOf('prepare_searchable')[1][1])).toMatch(/fast/i)
      expect(latestChannel).toBeDefined()

      const accurateToggle = within(panel).queryByRole('radio', { name: /accurate/i }) ?? fastToggle
      if (accurateToggle) await user.click(accurateToggle)
      await waitFor(() => expect(within(panel).getByRole('button', { name: 'Make searchable' })).toBeEnabled())
      await user.click(within(panel).getByRole('button', { name: 'Make searchable' }))
      await waitFor(() => expect(callsOf('prepare_searchable')).toHaveLength(3))
      expect(JSON.stringify(callsOf('prepare_searchable')[2][1])).not.toMatch(/"fast"/i)
    },
  )
})
