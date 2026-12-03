import SettingsView from './settings/SettingsView'
import NewDocumentDialog from './document/NewDocumentDialog'
import MenuPopup from './viewer/MenuPopup'
import ConversionDialog from './conversion/ConversionDialog'
import type { NewDocumentRequest } from './document/pageSizes'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { confirm } from '@tauri-apps/plugin-dialog'
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import {
  chooseOpenPath,
  chooseSavePath,
  chooseConversionPath,
  closeDocument,
  deletePages,
  documentInfo,
  extractPages,
  exportConversion,
  focusWindowWith,
  getOutline,
  getSignatureState,
  insertBlankPage,
  insertPagesFromFile,
  movePages,
  openDocument,
  ocrPages,
  scanEditPages,
  scanEligibility,
  newDocument,
  openWindow,
  quitCancelled,
  redo,
  rotatePages,
  saveCompressedCopy,
  saveDocument,
  saveDocumentAs,
  searchDocument,
  signWithCertificate,
  undo,
  printWindow,
  prepareMarkdown,
  rebuildMarkdown,
} from './api/ipc'
import type { ConversionFormat } from './api/ipc'
import { takeStartupPathOnce } from './api/startup'
import type { CertificateAppearance, DocInfo, Signature, OutlineItem, SaveOutcome, SearchHit } from './api/types'
import { adoptEdit, clampPage } from './document/editState'
import { extractDefaultPath, planPageAction } from './document/pageActions'
import type { PageAction } from './document/pageActions'
import { compressSavedMessage, saveMessage } from './saveMessage'
import { CompareView } from './compress/CompareView'
import { CompressSummary, compressProgressText } from './compress/CompressSummary'
import { CompressToolbar } from './compress/CompressToolbar'
import { compressedName } from './compress/size'
import { useCompress } from './compress/useCompress'
import { SearchablePanel } from './ocr/SearchablePanel'
import { useSearchable } from './ocr/useSearchable'
import { useScanEditing, type ScanEditSource } from './ocr/useScanEditing'
import { useOcrCancellation } from './ocr/useOcrCancellation'
import type { ApplyTextEdit } from './textedit/useTextEditing'
import { isEditableTarget, matchShortcut } from './shortcuts'
import { describeError, isCoreError } from './errors'
import { fitWidthZoom } from './viewer/layout'
import PageMenu from './viewer/PageMenu'
import PageView from './viewer/PageView'
import Outline from './viewer/Outline'
import PasswordDialog from './viewer/PasswordDialog'
import SearchBar from './viewer/SearchBar'
import Sidebar from './viewer/Sidebar'
import Thumbnails from './viewer/Thumbnails'
import ShellTabs from './shell/ShellTabs'
import TitleStrip from './shell/TitleStrip'
import { useShellTab } from './shell/tabs'
import { EditToolbar, FileToolbar, PagesToolbar } from './shell/toolbars'
import FormatPanel from './shell/FormatPanel'
import StatusBar, { countWords } from './shell/StatusBar'
import PrintSheet, { MAX_PRINT_PAGES } from './print/PrintSheet'
import { useEditorMode } from './shell/mode'
import type { EditorMode } from './shell/mode'
import { SIDEBAR_COLLAPSED_KEY, usePersistentFlag } from './shell/usePersistentFlag'
import { useTextEditLayer } from './textedit/TextEditLayer'
import { useLatestSearch } from './viewer/useLatestSearch'
import DropChoiceDialog from './drop/DropChoiceDialog'
import DropOverlay from './drop/DropOverlay'
import { DROP_COPY, dropInsertAt } from './drop/decideDrop'
import { useFileDrop } from './drop/useFileDrop'

import CertificateDialog, { copyName } from './sign/CertificateDialog'
import SignatureDialog from './sign/SignatureDialog'
import SignaturePicker from './sign/SignaturePicker'
import SignedBanner, { signatureLabel } from './sign/SignedBanner'
import { useSignatures } from './sign/useSignatures'
import { useSignatureState } from './sign/useSignatureState'
import { useStampPlacement } from './sign/useStampPlacement'
import { useMarkup } from './markup/useMarkup'
import { useImages } from './images/useImages'
import FormBanner from './forms/FormBanner'
import { useForms } from './forms/useForms'

const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p
/** A modal dialog (New Document, password) owns the keyboard: no app command opens over it. */
const modalOpen = () => document.querySelector('[aria-modal="true"]') !== null
const EDIT_IN_FLIGHT = 'An edit is still being applied — try again in a moment.'

export default function App() {
  const [doc, setDoc] = useState<DocInfo | null>(null)
  const [showNew, setShowNew] = useState(false)
  const [creating, setCreating] = useState(false)
  const createPending = useRef(false)
  const replacementPending = useRef(false)
  const [zoom, setZoom] = useState(1)
  const [hits, setHits] = useState<SearchHit[]>([])
  const [activeHit, setActiveHit] = useState(0)
  const [currentPage, setCurrentPage] = useState(0)
  const [selected, setSelected] = useState<number[]>([])
  const [jump, setJump] = useState<{ page: number; n: number } | null>(null)
  const [banner, setBanner] = useState<string | null>(null)
  const [conversion, setConversion] = useState<{ source: DocInfo; page: number; selected: number[] }>()
  const conversionDirty = useRef(false)
  const conversionApplying = useRef(false)
  // One PasswordDialog at a time (it uses static ids): for opening a file or inserting from one.
  // `rest`: dropped files still to insert once this one's password is given.
  const [pw, setPw] = useState<{
    path: string
    wrong: boolean
    purpose: 'open' | 'insert'
    at?: number
    rest?: string[]
  } | null>(null)
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null)
  // The drop-choice dialog (open here / new window) for files dropped on a window with a document.
  const [dropChoice, setDropChoice] = useState<{ paths: string[] } | null>(null)
  // Native confirmations awaiting an answer: a drop is refused while one is up.
  const asking = useRef(0)
  const latest = useLatestSearch<SearchHit[]>(doc?.id ?? null)
  const [tab, setTab] = useState<'pages' | 'outline'>('pages')
  const [outline, setOutline] = useState<OutlineItem[]>([])
  const latestOutline = useLatestSearch<OutlineItem[]>(doc?.id ?? null)
  const searchRef = useRef<HTMLInputElement>(null)
  const viewerRef = useRef<HTMLDivElement>(null)
  const docRef = useRef(doc) // for the window close handler, registered once
  useEffect(() => {
    docRef.current = doc
  }, [doc])

  const [shellTab, setShellTab] = useShellTab()
  const compressActive = shellTab === 'compress'
  const compressActiveRef = useRef(compressActive)
  useLayoutEffect(() => {
    compressActiveRef.current = compressActive
  }, [compressActive])
  const [sidebarCollapsed, setSidebarCollapsed] = usePersistentFlag(SIDEBAR_COLLAPSED_KEY, false)
  const [mode, setMode] = useEditorMode()
  const viewing = mode === 'viewing'
  const [formatPanelCollapsed, setFormatPanelCollapsed] = usePersistentFlag('pdf-editor.formatPanelCollapsed', false)
  const toggleSidebar = useCallback(() => {
    if (docRef.current) setSidebarCollapsed((collapsed) => !collapsed)
  }, [setSidebarCollapsed])

  // The outline reflects the current revision: refetch on every content change; stale responses are dropped.
  const docId = doc?.id ?? null
  const docRevision = doc?.revision
  useEffect(() => {
    if (docId === null) return
    void latestOutline(getOutline(docId))
      .then((items) => {
        if (items !== null) setOutline(items)
      })
      .catch(() => setOutline([])) // an unreadable outline is not worth a banner
  }, [docId, docRevision, latestOutline])

  const report = useCallback((e: unknown) => {
    const message = isCoreError(e) ? describeError(e) : String(e)
    if (message) setBanner(message)
  }, [])

  const [sourceVersion, setSourceVersion] = useState(0)
  const signatureState = useSignatureState(docId, !!doc?.path, sourceVersion)
  const signed = signatureState?.kind === 'signed'
  const [signingDialog, setSigningDialog] = useState<'stamp' | 'library' | 'certificate' | 'info'>()
  const [signaturePopup, setSignaturePopup] = useState<{ doc: number; anchor: HTMLButtonElement; x: number; y: number }>()
  const signatureMenu = signaturePopup?.doc === docId && shellTab === 'edit' && !viewing ? signaturePopup : undefined
  const library = useSignatures({ enabled: !!signatureMenu || signingDialog === 'stamp' || signingDialog === 'library' || signingDialog === 'certificate' })
  const signatureConsent = useRef<number | null>(null)
  const compression = useCompress({ doc, active: compressActive, sourceVersion, onError: report })
  const { result: compressedResult, stale: compressStale, running: compressRunning } = compression
  const saveablePreview = compressedResult && !compressStale && !compressRunning
    && compressedResult.report.bytesAfter < compressedResult.report.bytesBefore ? compressedResult : null
  const saveablePreviewRef = useRef(saveablePreview)
  const savingCompressed = useRef(false)
  useLayoutEffect(() => {
    saveablePreviewRef.current = saveablePreview
  }, [saveablePreview])

  /** A native confirmation, counted in `asking` while it is up. */
  const ask = useCallback(async (message: string) => {
    asking.current += 1
    try {
      return await confirm(message)
    } finally {
      asking.current -= 1
    }
  }, [])

  const authorizeSignatureChange = useCallback(async () => {
    if (docId === null || signatureConsent.current === docId) return true
    if (asking.current > 0) return false
    try {
      const state = signatureState ?? await getSignatureState(docId).catch(() => undefined)
      if (docRef.current?.id !== docId) return false
      if (state?.kind === 'signed') {
        if (!await ask('Editing or compressing this PDF will invalidate its certificate signature in the edited copy. Continue?')
          || docRef.current?.id !== docId) return false
        signatureConsent.current = docId
      }
      return true
    } catch (error) {
      report(error)
      return false
    }
  }, [ask, docId, report, signatureState])

  /** True when there is nothing unsaved to lose, or the user agrees to discard it. */
  const confirmDiscard = useCallback(
    async (d: DocInfo | null) => {
      if (!d?.dirty) return true
      try {
        return await ask(`Discard unsaved changes to ${d.title}?`)
      } catch (e) {
        report(e)
        return false
      }
    },
    [ask, report],
  )

  const editsInFlight = useRef(0)

  /**
   * Adopts the DocInfo an edit (page op, undo, redo) resolves to; null on failure or when the
   * result was not adopted (another document is open, or a newer revision is already shown).
   * Pass a function to serialize: it is not started (null) while another edit is in flight.
   * A promise is already running in the core, so its result is always considered.
   * `onError` may claim an error (return true) so it is not shown in the banner.
   */
  const applyEdit = useCallback(
    async (
      p: Promise<DocInfo> | (() => Promise<DocInfo>),
      onError?: (e: unknown) => boolean,
    ): Promise<DocInfo | null> => {
      if (createPending.current) return null
      if (typeof p === 'function' && editsInFlight.current > 0) return null
      editsInFlight.current += 1
      try {
        const next = await (typeof p === 'function' ? p() : p)
        if (adoptEdit(docRef.current, next) !== next) return null
        docRef.current = next // visible to the next edit before React re-renders
        setDoc((d) => adoptEdit(d, next))
        setHits([]) // hit rects are for the old page layout
        setActiveHit(0)
        void latest(Promise.resolve([])) // invalidate in-flight searches
        setCurrentPage((cur) => clampPage(cur, next.pages.length))
        setSelected((s) => (s.every((p) => p < next.pages.length) ? s : s.filter((p) => p < next.pages.length)))
        return next
      } catch (e) {
        if (!onError?.(e)) report(e)
        return null
      } finally {
        editsInFlight.current -= 1
      }
    },
    [latest, report],
  )

  const editLocked = useCallback(() => editsInFlight.current > 0, [])
  const recognizeOnEdit = useRef<{ doc: number; revision: number; page: number }>()
  const scanSource = useMemo<ScanEditSource | undefined>(() => {
    if (docId === null || docRevision === undefined || shellTab !== 'edit' || viewing) return
    return { doc: docId, revision: docRevision, page: currentPage, sourceVersion }
  }, [docId, docRevision, shellTab, viewing, currentPage, sourceVersion])
  const [ocrRequest, setOcrRequest] = useState<{ doc: number; scan?: ScanEditSource; autoStart?: boolean }>()
  const activeOcrRequest = ocrRequest?.doc === docId && (!ocrRequest.scan || ocrRequest.scan === scanSource)
    ? ocrRequest : undefined
  const scanOpen = !!activeOcrRequest?.scan
  const ocrOpen = !!activeOcrRequest && !scanOpen
  const ocrCancellation = useOcrCancellation()
  const scanEditing = useScanEditing(activeOcrRequest?.scan, ocrCancellation, activeOcrRequest?.autoStart)
  const closeScanEditing = useCallback(() => setOcrRequest((request) => request?.scan ? undefined : request), [])

  const text = useTextEditLayer({
    doc, currentPage, enabled: shellTab === 'edit' && !viewing, applyEdit, report, busy: editLocked,
    scan: scanEditing.prepared, onScanFinished: closeScanEditing, onScanBlock: routeScanBlock,
  })
  const { editing, cancel } = text
  const stamp = useStampPlacement(doc, currentPage, text.textMode && !editing, applyEdit)
  const markup = useMarkup(doc, text.textMode && !editing && !stamp.active, applyEdit)
  const forms = useForms(doc, text.textMode && !editing && !stamp.active && !markup.active, applyEdit)
  // Enabled whenever the editor is on: choosing a file cancels the other tools itself (see `onInsertImage`).
  const images = useImages(doc, text.textMode && !editing, applyEdit, setBanner)

  const [scanPages, setScanPages] = useState<{ doc: number; revision: number; pages: number[] }>()
  const [scanEditEligible, setScanEditEligible] = useState<{ doc: number; revision: number; pages: number[] }>()
  // Why text recognition cannot run on this Mac; undefined when it can.
  const [ocrUnavailable, setOcrUnavailable] = useState<string>()
  const [dismissedScanSuggestion, setDismissedScanSuggestion] = useState<number>()
  const scanEligible = scanPages?.doc === docId && scanPages.revision === docRevision ? scanPages.pages : []
  const canEditScan = scanEditEligible?.doc === docId && scanEditEligible.revision === docRevision
    && scanEditEligible.pages.includes(currentPage)
  const applySearchableEdit: ApplyTextEdit = (edit, onError) => {
    if (editing || viewing) return Promise.resolve(null)
    return applyEdit(edit, onError)
  }
  const searchable = useSearchable({
    docId, revision: docRevision, sourceVersion, applyEdit: applySearchableEdit, sharedCancellation: ocrCancellation,
  })
  const suggestSearchable = docId !== null && dismissedScanSuggestion !== docId
    && shellTab === 'edit' && !viewing && !editing && !creating && !activeOcrRequest
    && !stamp.active && !markup.active && !forms.filling && !text.boxTool
    && searchable.status.kind !== 'running' && searchable.status.kind !== 'committing'
    && scanEligible.includes(currentPage) && !ocrUnavailable
  const hasScanPages = scanEligible.length > 0
    || (scanEditEligible?.doc === docId && scanEditEligible.revision === docRevision && scanEditEligible.pages.length > 0)

  useEffect(() => {
    if (docId === null || docRevision === undefined || shellTab !== 'edit') return
    let live = true
    const eligible = (list: { pages: { page: number; eligible: boolean }[] }) =>
      list.pages.filter((entry) => entry.eligible).map((entry) => entry.page)
    // One combined call; the two separate checks remain as the fallback.
    const separately = () => Promise.all([
      ocrPages(docId, docRevision).then(eligible).catch(() => []),
      scanEditPages(docId, docRevision).then(eligible).catch(() => []),
    ]).then(([ocrPages, scanEditPages]) => ({ ocrPages, scanEditPages, availability: undefined }))
    void scanEligibility(docId, docRevision)
      .then((result) => result?.ocrPages ? result : separately(), separately)
      .then(({ ocrPages, scanEditPages, availability }) => {
        if (!live) return
        setOcrUnavailable(availability && !availability.available
          ? availability.detail ?? 'Apple Vision text recognition is unavailable on this Mac.' : undefined)
        setScanPages({ doc: docId, revision: docRevision, pages: ocrPages })
        setScanEditEligible({ doc: docId, revision: docRevision, pages: scanEditPages })
      })
    return () => { live = false }
  }, [docId, docRevision, shellTab])

  useEffect(() => {
    const requested = recognizeOnEdit.current
    if (!requested || !scanSource) return
    if (requested.doc !== scanSource.doc || requested.revision !== scanSource.revision || requested.page !== scanSource.page) {
      recognizeOnEdit.current = undefined
      return
    }
    if (scanPages?.doc !== requested.doc || scanPages.revision !== requested.revision ||
        scanEditEligible?.doc !== requested.doc || scanEditEligible.revision !== requested.revision) return
    recognizeOnEdit.current = undefined
    if (!ocrUnavailable && !activeOcrRequest && !editing && !forms.filling && !markup.active && !stamp.active
      && !images.active && !text.boxTool && !editLocked() && !modalOpen()
      && scanPages.pages.includes(requested.page) && scanEditEligible.pages.includes(requested.page)) {
      setOcrRequest({ doc: requested.doc, scan: scanSource, autoStart: true })
    }
  }, [activeOcrRequest, editLocked, editing, forms.filling, images.active, markup.active, ocrUnavailable, scanEditEligible,
    scanPages, scanSource, stamp.active, text.boxTool])

  function openSearchable() {
    if (docId === null || editing || viewing || modalOpen() || editLocked()) return
    if (ocrOpen) {
      searchable.cancel()
      setOcrRequest(undefined)
      return
    }
    if (!scanEligible.length) return
    scanEditing.release()
    setOcrRequest({ doc: docId })
    void searchable.start(scanEligible.includes(currentPage) ? [currentPage] : scanEligible)
  }

  function openScanEditing(autoStart = false) {
    if (!scanSource || !canEditScan || editing || modalOpen() || editLocked()
      || searchable.status.kind === 'running' || searchable.status.kind === 'committing') return
    if (scanOpen) return closeScanEditing()
    cancel()
    stamp.cancel()
    markup.cancel()
    images.cancel()
    forms.setFilling(false)
    setOcrRequest({ doc: scanSource.doc, scan: scanSource, autoStart })
  }

  function routeScanBlock(page: number) {
    if (page !== currentPage || !canEditScan || ocrUnavailable) return false
    if (!scanOpen) openScanEditing(true)
    return true
  }

  /** Switches Viewing/Editing; entering Editing goes through the signed-document confirmation. `after` runs once it is entered. */
  function switchMode(next: EditorMode, after?: () => void) {
    if (modalOpen() || next === mode) return
    if (next === 'viewing') {
      recognizeOnEdit.current = undefined
      setSignaturePopup(undefined)
      cancel()
      stamp.cancel()
      images.cancel()
      forms.setFilling(false)
      if (shellTab === 'edit') setShellTab('file')
      setMode(next)
      return
    }
    const edit = () => {
      const current = docRef.current
      if (current && !after) recognizeOnEdit.current = { doc: current.id, revision: current.revision, page: currentPage }
      setShellTab('edit')
      setMode(next)
      after?.()
    }
    if (!signatureState || signed) {
      void authorizeSignatureChange().then((allowed) => { if (allowed && !modalOpen()) edit() })
    } else edit()
  }

  function fillForm() {
    if (viewing) return switchMode('editing', () => forms.setFilling(true))
    closeScanEditing()
    setShellTab('edit')
    forms.setFilling(true)
  }

  function startSignaturePlacement(signature: Signature) {
    closeScanEditing()
    cancel()
    markup.cancel()
    images.cancel()
    forms.setFilling(false)
    setSigningDialog(undefined)
    stamp.start(signature)
  }
  // An open text block is not in the document until it commits. Save and Open wait for it
  // (they are disabled, and their shortcuts do nothing) rather than ignoring the typed text.
  const cancelRef = useRef(cancel) // for the window close handler, registered once
  useEffect(() => {
    cancelRef.current = cancel
  }, [cancel])

  const onUndo = useCallback(() => {
    const d = doc
    if (!editing && !viewing && !createPending.current && d?.canUndo) void applyEdit(() => undo(d.id))
  }, [doc, applyEdit, editing, viewing])

  const onRedo = useCallback(() => {
    const d = doc
    if (!editing && !viewing && !createPending.current && d?.canRedo) void applyEdit(() => redo(d.id))
  }, [doc, applyEdit, editing, viewing])

  const onMove = useCallback(
    async (pages: number[], to: number) => {
      const d = doc
      if (!d || editing || viewing || compressActive || createPending.current) return
      const next = await applyEdit(() => movePages(d.id, pages, to))
      if (next) setSelected(Array.from({ length: pages.length }, (_, i) => to + i))
    },
    [doc, applyEdit, editing, viewing, compressActive],
  )

  /**
   * After a successful save: refresh so `dirty` (and Save As's new path) come from the core.
   * An edit may land while the refresh is in flight; `adoptEdit` keeps that newer revision
   * instead of the stale clean info, the same way `applyEdit` does.
   */
  const refreshInfo = async (id: number) => {
    const next = await documentInfo(id)
    if (next.id !== id || adoptEdit(docRef.current, next) !== next) return
    docRef.current = next // visible to the next edit before React re-renders
    setDoc((d) => adoptEdit(d, next))
  }

  // Every opened document starts in Viewing; a new blank document is made to be typed into.
  const showDocument = useCallback((next: DocInfo | null, startMode: EditorMode = 'viewing') => {
    cancel()
    setMode(startMode)
    setShellTab(startMode === 'editing' ? 'edit' : 'file')
    setPw(null)
    setMenu(null)
    setBanner(null)
    setConversion(undefined)
    setOcrRequest(undefined)
    setSignaturePopup(undefined)
    recognizeOnEdit.current = undefined
    conversionDirty.current = false
    setDoc(next)
    setOutline([]) // the previous document's outline must not linger
    setSelected([])
    setHits([])
    setActiveHit(0)
    setCurrentPage(0)
    setZoom(1)
    setJump({ page: 0, n: 0 })
    docRef.current = next
  }, [cancel, setMode, setShellTab])

  async function closeCurrentDocument() {
    const source = docRef.current
    if (!source || editing || replacementPending.current || modalOpen()) return
    if (editLocked()) return setBanner(EDIT_IN_FLIGHT)
    replacementPending.current = true
    try {
      if (!await confirmDiscard(source)) return
      if (docRef.current?.id !== source.id || docRef.current.revision !== source.revision || editLocked()) {
        setBanner('The document changed. Try closing it again.')
        return
      }
      editsInFlight.current += 1
      try {
        await closeDocument(source.id)
        showDocument(null)
      } finally {
        editsInFlight.current -= 1
      }
    } catch (error) {
      report(error)
    } finally {
      replacementPending.current = false
    }
  }

  function openConversion() {
    if (!doc?.pages.length || editing || creating || editLocked() || replacementPending.current || modalOpen()) return
    setConversion({ source: doc, page: currentPage, selected })
  }

  async function closeConversion(applied = false) {
    if (!applied && conversionDirty.current) {
      try {
        if (!await ask('Discard your unsaved Markdown changes?')) return
      } catch (error) {
        report(error)
        return
      }
    }
    conversionDirty.current = false
    setConversion(undefined)
  }

  function currentConversionSource(source: DocInfo) {
    if (docRef.current?.id !== source.id || docRef.current.revision !== source.revision) throw { kind: 'Stale' }
  }

  async function saveConversion(source: DocInfo, pages: number[], format: ConversionFormat, markdown?: string) {
    const name = source.title.replace(/\.pdf$/i, '')
    const dest = await chooseConversionPath(format, `${name}.${format === 'markdown' ? 'md' : 'docx'}`)
    if (!dest) return false
    currentConversionSource(source)
    await exportConversion(source.id, source.revision, pages, format, dest, markdown)
    return true
  }

  async function applyConversion(source: DocInfo, pages: number[], markdown: string, replace: boolean) {
    if (editLocked() || replacementPending.current) throw { kind: 'Stale' }
    currentConversionSource(source)
    replacementPending.current = true
    conversionApplying.current = true
    try {
      if (replace) {
        if (!await ask('Replace the chosen pages with the Markdown layout? Annotations and form fields on those pages will be removed.')) return false
        if (!await authorizeSignatureChange()) return false
        currentConversionSource(source)
        const next = await applyEdit(
          () => rebuildMarkdown(source.id, source.revision, pages, markdown, true),
          (error) => { throw error },
        )
        return !!next
      }
      if (!await confirmDiscard(source)) return false
      currentConversionSource(source)
      editsInFlight.current += 1
      try {
        const next = await rebuildMarkdown(source.id, source.revision, pages, markdown, false)
        await closeDocument(source.id).catch(() => {})
        showDocument(next, 'editing')
        return true
      } finally {
        editsInFlight.current -= 1
      }
    } finally {
      conversionApplying.current = false
      replacementPending.current = false
    }
  }

  const onNew = useCallback(() => {
    if (!editing && !replacementPending.current && !modalOpen()) setShowNew(true)
  }, [editing])

  // Rust sends File ▸ New to the focused window only; listen on this window, not app-wide.
  useEffect(() => {
    let disposed = false
    let unlisten: (() => void) | undefined
    void getCurrentWindow().listen('menu-new-document', onNew).then((stop) => {
      if (disposed) stop()
      else unlisten = stop
    }).catch(report)
    return () => { disposed = true; unlisten?.() }
  }, [onNew, report])

  async function onCreate(request: NewDocumentRequest) {
    if (replacementPending.current || editing) return
    if (editsInFlight.current > 0) {
      setBanner(EDIT_IN_FLIGHT)
      return
    }
    replacementPending.current = true
    createPending.current = true
    setCreating(true)
    try {
      if (!await confirmDiscard(doc)) return
      if (docRef.current?.id !== doc?.id || docRef.current?.revision !== doc?.revision) {
        setBanner('The document changed. Try creating the new document again.')
        return
      }
      const next = await newDocument(request.widthPt, request.heightPt, request.pages)
      if (doc) await closeDocument(doc.id).catch(() => {})
      showDocument(next, 'editing')
      setShowNew(false)
    } catch (error) {
      report(error)
    } finally {
      createPending.current = false
      replacementPending.current = false
      setCreating(false)
    }
  }

  const tryOpen = useCallback(
    async (path: string, password?: string) => {
      try {
        const next = await openDocument(path, password)
        if (doc) await closeDocument(doc.id).catch(() => {})
        showDocument(next)
      } catch (e) {
        if (isCoreError(e) && (e.kind === 'PasswordRequired' || e.kind === 'WrongPassword')) {
          setPw({ path, wrong: e.kind === 'WrongPassword', purpose: 'open' })
        } else {
          report(e)
        }
      }
    },
    [doc, report, showDocument],
  )

  async function signCopy(certificate: string, password: string, dest: string, appearance?: CertificateAppearance) {
    if (!doc || replacementPending.current || editsInFlight.current > 0) throw { kind: 'Stale' }
    const source = doc
    const start = () => docRef.current?.id === source.id && docRef.current.revision === source.revision
    replacementPending.current = true
    editsInFlight.current += 1
    try {
      if (source.dirty && !await ask('Sign the current changes into the copy and close the unsaved original?')) return
      if (!start()) throw { kind: 'Stale' }
      const path = await signWithCertificate(source.id, source.revision, certificate, password, dest, appearance)
      setSigningDialog(undefined)
      const saved = `Signed copy saved to ${baseName(path)}.`
      try {
        const next = await openDocument(path)
        await closeDocument(source.id).catch(() => {})
        stamp.cancel()
        showDocument(next, 'viewing')
        setBanner(saved)
      } catch (error) {
        const message = isCoreError(error) ? describeError(error) : String(error)
        setBanner(`${saved} Could not open the copy. ${message}`)
      }
    } finally {
      editsInFlight.current -= 1
      replacementPending.current = false
    }
  }

  // A window opened for a file (not the main window) opens it once at load. Under StrictMode the
  // first mount is disposed before the shared request resolves, so only the live mount opens it.
  const tryOpenRef = useRef(tryOpen)
  useEffect(() => {
    tryOpenRef.current = tryOpen
  }, [tryOpen])
  useEffect(() => {
    if (getCurrentWindow().label === 'main') return
    let disposed = false
    replacementPending.current = true
    void takeStartupPathOnce()
      .then((path) => (path && !disposed ? tryOpenRef.current(path) : undefined))
      .catch((e) => {
        if (!disposed) report(e)
      })
      .finally(() => {
        if (!disposed) replacementPending.current = false
      })
    return () => {
      disposed = true
      replacementPending.current = false
    }
  }, [report])

  /**
   * Opens the first path `pick` resolves to in this window, replacing the document after the
   * discard confirmation, one replacement at a time. Any further paths (dropped files) open in
   * new windows once the first is accepted.
   */
  const openHere = useCallback(
    async (pick: () => Promise<string[]>) => {
      if (editing || replacementPending.current || conversion) return
      // Like close and New: replacing the document under a pending edit (for example a
      // multi-file insert) would drop the rest of that edit.
      if (editsInFlight.current > 0) return setBanner(EDIT_IN_FLIGHT)
      replacementPending.current = true
      try {
        const [first, ...rest] = await pick()
        if (first === undefined || !(await confirmDiscard(docRef.current))) return
        if (editsInFlight.current > 0) return setBanner(EDIT_IN_FLIGHT) // one started meanwhile
        await tryOpen(first)
        for (const path of rest) await openWindow(path).catch(report)
      } catch (e) {
        report(e)
      } finally {
        replacementPending.current = false
      }
    },
    [tryOpen, confirmDiscard, report, editing, conversion],
  )

  const onOpen = useCallback(
    () =>
      openHere(async () => {
        const picked = await chooseOpenPath()
        return picked ? [picked] : []
      }),
    [openHere],
  )

  /**
   * Drops the dropped paths that are already open: one open in another window focuses that
   * window; one open here says so. Paths are compared by Rust after resolving symlinks.
   */
  const skipAlreadyOpen = useCallback(
    async (paths: string[]) => {
      const here = getCurrentWindow().label
      const keep: string[] = []
      for (const path of paths) {
        try {
          const owner = await focusWindowWith(path)
          if (owner === null) keep.push(path)
          else if (owner === here) setBanner(`${baseName(path)} is already open.`)
        } catch (e) {
          report(e)
        }
      }
      return keep
    },
    [report],
  )

  /** Files dropped on a window with a document: ask where they open (one dialog for all). */
  const askDropped = useCallback(
    async (paths: string[]) => {
      if (replacementPending.current) return
      replacementPending.current = true // no other drop or open while the check runs
      let keep: string[]
      try {
        keep = await skipAlreadyOpen(paths)
      } finally {
        replacementPending.current = false
      }
      if (keep.length === 0) return
      if (modalOpen() || asking.current > 0) return setBanner(DROP_COPY.refuseModal)
      setDropChoice({ paths: keep })
    },
    [skipAlreadyOpen],
  )

  const onDropNewWindow = async (paths: string[]) => {
    setDropChoice(null)
    for (const path of paths) await openWindow(path).catch(report)
  }

  const onDropHere = (paths: string[]) => {
    setDropChoice(null)
    void openHere(async () => paths)
  }

  const afterSave = (docId: number, o: SaveOutcome) => {
    setBanner(saveMessage(o))
    // Even saving a clean document can replace the bytes used as the compression baseline.
    if (docRef.current?.id === docId) setSourceVersion((version) => version + 1)
  }

  const confirmEncrypted = async () => {
    try {
      return !doc?.encrypted || (await ask('The saved copy may not keep its password protection. Continue?'))
    } catch (e) {
      report(e)
      return false
    }
  }

  async function onSaveCompressed() {
    const result = saveablePreviewRef.current
    if (!doc || !result || savingCompressed.current) return
    savingCompressed.current = true
    try {
      if (doc.encrypted && !(await confirmEncrypted())) return
      if (saveablePreviewRef.current !== result) return
      const dest = await chooseSavePath(compressedName(doc.path, doc.title))
      if (!dest || saveablePreviewRef.current !== result) return
      const outcome = await saveCompressedCopy(doc.id, result.preview.id, dest)
      setBanner(compressSavedMessage(outcome))
    } catch (e) {
      if (isCoreError(e) && e.kind === 'Stale') {
        if (docRef.current?.id === doc.id) setSourceVersion((version) => version + 1)
      } else {
        report(e)
      }
    } finally {
      savingCompressed.current = false
    }
  }

  // Printing: the native dialog prints the web view, so a print-only sheet of the pages is shown
  // while it is open (see PrintSheet). The dialog does not block, so the sheet stays until the
  // user next touches the window.
  const [printing, setPrinting] = useState<{ doc: DocInfo; attempt: number } | null>(null)
  const printAttempt = useRef(0)
  const printReady = useRef(false)
  const onPrint = useCallback(() => {
    const d = docRef.current
    if (!d || editing || createPending.current) return
    if (d.pages.length > MAX_PRINT_PAGES) {
      setBanner(`Printing is limited to ${MAX_PRINT_PAGES} pages. Use Extract on the Pages tab to print part of the document.`)
      return
    }
    const attempt = ++printAttempt.current
    setPrinting((current) => current ?? { doc: d, attempt })
  }, [editing])
  const onPrintReady = useCallback(() => {
    printReady.current = true
    void printWindow().catch((error) => {
      printReady.current = false
      setPrinting(null)
      report(error)
    })
  }, [report])
  const onPrintPageError = (page: number) => {
    setPrinting(null)
    setBanner(`Could not render page ${page + 1} for printing. Try printing again.`)
  }
  useEffect(() => {
    if (!printing) return
    const stop = () => {
      printReady.current = false
      setPrinting(null)
    }
    const onInput = () => {
      if (printReady.current) stop()
    }
    // The window receives input again after the native sheet closes. Clear the old sheet
    // before the shortcut handler runs so that first key press can start another print.
    window.addEventListener('pointerdown', onInput, true)
    window.addEventListener('keydown', onInput, true)
    const giveUp = window.setTimeout(stop, 10 * 60 * 1000)
    return () => {
      window.clearTimeout(giveUp)
      window.removeEventListener('pointerdown', onInput, true)
      window.removeEventListener('keydown', onInput, true)
    }
  }, [printing])
  // A sheet belongs to the document it was made for; another document replaces it.
  const sheet = printing && doc?.id === printing.doc.id ? printing : null

  const onSaveAs = useCallback(async () => {
    if (!doc || editing || createPending.current || !(await confirmEncrypted())) return
    try {
      const signedEdit = signed && doc.dirty
      const dest = await chooseSavePath(signedEdit ? copyName(doc, 'edited') : doc.path ?? `${doc.title}.pdf`)
      if (!dest || docRef.current?.id !== doc.id || modalOpen()) return
      const overwrite = signedEdit && doc.path === dest
      if (overwrite && !await ask('Overwrite the signed original and invalidate its certificate signature?')) return
      const o = await saveDocumentAs(doc.id, dest, overwrite)
      setDoc((d) => (d && d.id === doc.id ? { ...d, path: o.path } : d))
      afterSave(doc.id, o)
      await refreshInfo(doc.id)
    } catch (e) {
      report(e)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc, editing, signed, ask])

  const onSave = useCallback(async () => {
    if (!doc || editing || createPending.current) return
    if (doc.path === null || (signed && doc.dirty)) return onSaveAs()
    if (!(await confirmEncrypted())) return
    try {
      const o = await saveDocument(doc.id)
      afterSave(doc.id, o)
      await refreshInfo(doc.id)
    } catch (e) {
      report(e)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc, editing, onSaveAs, signed])

  /**
   * Inserts every page of each source, in order, starting at `at` (one undo step per file), then
   * selects the inserted range. The edit lock is held for the whole batch, so no other edit or
   * window close can come between two files. A protected file opens the password prompt and the
   * files after it wait for it; a file that fails is named in the banner and the rest continue.
   */
  const tryInsert = useCallback(
    async (sources: string[], at: number, password?: string) => {
      const d = docRef.current
      if (!d || viewing || createPending.current) return
      if (editsInFlight.current > 0) return setBanner(EDIT_IN_FLIGHT)
      editsInFlight.current += 1
      let pos = at
      let prompted = false
      const failed: string[] = []
      try {
        for (const [i, source] of sources.entries()) {
          const cur = docRef.current
          if (cur?.id !== d.id) break // the document was replaced: the rest would land in another one
          const before = cur.pages.length
          let claimed = false
          // Promise form: the batch already holds the lock that the function form would wait for.
          const next = await applyEdit(insertPagesFromFile(d.id, pos, source, i === 0 ? password : undefined), (e) => {
            claimed = true
            if (isCoreError(e) && (e.kind === 'PasswordRequired' || e.kind === 'WrongPassword')) {
              setPw({ path: source, wrong: e.kind === 'WrongPassword', purpose: 'insert', at: pos, rest: sources.slice(i + 1) })
              prompted = true
            } else {
              failed.push(`${baseName(source)}: ${isCoreError(e) ? describeError(e) : String(e)}`)
            }
            return true
          })
          if (prompted) break
          if (next) pos += next.pages.length - before
          else if (!claimed) break // not adopted: another document or a newer revision is shown
        }
      } finally {
        editsInFlight.current -= 1
      }
      if (!prompted) setPw(null)
      if (failed.length > 0) setBanner(failed.join('\n'))
      // The document may have been replaced while a file was pending: its pages are not ours.
      if (pos > at && docRef.current?.id === d.id) setSelected(Array.from({ length: pos - at }, (_, i) => at + i))
    },
    [applyEdit, viewing],
  )

  const runPageAction = useCallback(
    async (a: PageAction, targetPage?: number) => {
      const d = doc
      if (!d || editing || viewing || compressActive || createPending.current) return
      const targets = targetPage !== undefined ? [targetPage] : selected.length > 0 ? selected : [currentPage]
      const call = planPageAction(a, targets, d.pages)
      switch (call.kind) {
        case 'refuse':
          return setBanner(call.message)
        case 'rotate':
          return void (await applyEdit(() => rotatePages(d.id, call.pages, call.quarterTurns)))
        case 'delete': {
          const next = await applyEdit(() => deletePages(d.id, call.pages))
          if (next) setSelected([])
          return
        }
        case 'insertBlank': {
          const next = await applyEdit(() => insertBlankPage(d.id, call.at, call.widthPt, call.heightPt))
          if (next) setSelected([call.at])
          return
        }
        case 'insertFromFile':
          try {
            const source = await chooseOpenPath()
            if (source) await tryInsert([source], call.at)
          } catch (e) {
            report(e)
          }
          return
        case 'extract':
          if (!(await confirmEncrypted())) return
          try {
            const dest = await chooseSavePath(extractDefaultPath(d.path ?? `${d.title}.pdf`))
            if (!dest) return
            const written = await extractPages(d.id, call.pages, dest)
            const n = call.pages.length
            setBanner(`Extracted ${n} page${n === 1 ? '' : 's'} to ${baseName(written)}.`)
          } catch (e) {
            report(e)
          }
          return
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [doc, selected, currentPage, applyEdit, tryInsert, report, editing, viewing, compressActive],
  )

  const onThumbContextMenu = (page: number, x: number, y: number) => {
    if (editing || viewing || compressActive || createPending.current) return
    if (!selected.includes(page)) setSelected([page])
    setMenu({ x, y })
  }

  const navigateToPage = (page: number) => {
    if (compressActiveRef.current) setCurrentPage(page)
    setJump((j) => ({ page, n: (j?.n ?? 0) + 1 }))
  }

  const onSearch = async (q: string) => {
    if (!doc) return
    if (!q.trim()) {
      void latest(Promise.resolve([])) // invalidate in-flight searches
      setHits([])
      return
    }
    try {
      const res = await latest(searchDocument(doc.id, q))
      if (res === null) return
      setHits(res)
      setActiveHit(0)
      if (compressActiveRef.current && res[0]) navigateToPage(res[0].page)
    } catch (e) {
      report(e)
    }
  }

  const onFitWidth = () => {
    const selector = compressActive ? '.compress-compare-scroll' : '.pageview'
    const width = viewerRef.current?.querySelector(selector)?.clientWidth ?? 0
    const pages = compressActive ? doc?.pages.slice(currentPage, currentPage + 1) : doc?.pages
    if (!pages?.length || width <= 0) return
    const z = fitWidthZoom(pages, compressActive ? width / 2 : width)
    if (z > 0) setZoom(z)
  }

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const s = matchShortcut(e, isEditableTarget(e.target))
      if (s === null) return // includes ⌘Z in the search box: native text undo
      if (modalOpen()) return // the dialog's own fields keep native editing keys
      e.preventDefault()
      switch (s) {
        case 'new':
          return onNew()
        case 'open':
          return void onOpen()
        case 'save':
          return void onSave()
        case 'saveAs':
          return void onSaveAs()
        case 'print':
          return onPrint()
        case 'find':
          return searchRef.current?.focus()
        case 'undo':
          return onUndo()
        case 'redo':
          return onRedo()
        case 'toggleSidebar':
          return toggleSidebar()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onNew, onOpen, onSave, onSaveAs, onPrint, onUndo, onRedo, toggleSidebar])

  // Closing the window with unsaved changes asks first (needs core:window:allow-destroy).
  // While an edit is still being applied the close is refused with a banner instead: the
  // document it would ask about is not the one the edit produces, so asking could lose it.
  // An open text block is cancelled without committing and without asking, but only once the
  // close goes ahead; a refused or declined close keeps it.
  useEffect(() => {
    let unlisten: (() => void) | undefined
    let disposed = false
    Promise.resolve()
      .then(() =>
        getCurrentWindow().onCloseRequested(async (e) => {
          // A refused close also stops a ⌘Q in progress, so later windows are not asked.
          if (editsInFlight.current > 0 || createPending.current || conversionApplying.current) {
            e.preventDefault()
            void quitCancelled().catch(() => {})
            setBanner(EDIT_IN_FLIGHT)
            return
          }
          const discardMarkdown = !conversionDirty.current
            || await ask('Discard your unsaved Markdown changes?').catch(() => false)
          if (!discardMarkdown || !(await confirmDiscard(docRef.current))) {
            e.preventDefault()
            void quitCancelled().catch(() => {})
            return
          }
          cancelRef.current()
        }),
      )
      .then((u) => (disposed ? u() : (unlisten = u)))
      .catch(report)
    return () => {
      disposed = true
      unlisten?.()
    }
  }, [ask, confirmDiscard, report])

  // Dropped files: what happens depends on the window's state at drop time (decideDrop).
  const drop = useFileDrop({
    state: () => ({
      hasDoc: docRef.current !== null,
      textMode: text.textMode,
      blockOpen: editing,
      editBusy: editsInFlight.current > 0 || createPending.current || replacementPending.current,
      modalOpen: pw !== null || dropChoice !== null || showNew || asking.current > 0 || modalOpen(),
    }),
    onOpen: (paths) => void openHere(() => skipAlreadyOpen(paths)),
    onAsk: (paths) => void askDropped(paths),
    onInsert: (paths, before) => void tryInsert(paths, dropInsertAt(before, docRef.current?.pages.length ?? 0)),
    onBanner: setBanner,
    onDropStart: () => setMenu(null),
  })

  const step = (delta: 1 | -1) => {
    const next = hits.length ? (activeHit + delta + hits.length) % hits.length : 0
    setActiveHit(next)
    if (compressActive && hits[next]) navigateToPage(hits[next].page)
  }
  const pageHits = hits.length

  return (
    <div className="app">
      <TitleStrip
        fileName={doc?.title}
        dirty={doc?.dirty ?? false}
        hasDoc={doc !== null}
        canUndo={!editing && !viewing && (doc?.canUndo ?? false)}
        canRedo={!editing && !viewing && (doc?.canRedo ?? false)}
        onUndo={onUndo}
        onRedo={onRedo}
        zoom={zoom}
        onZoom={setZoom}
        onFitWidth={onFitWidth}
        mode={mode}
        modeLocked={editing}
        onMode={(next) => switchMode(next)}
        sidebarCollapsed={sidebarCollapsed}
        onToggleSidebar={toggleSidebar}
        search={
          <SearchBar
            key={doc?.id}
            ref={searchRef}
            onSearch={(q) => void onSearch(q)}
            hitCount={pageHits}
            active={activeHit}
            onStep={step}
          />
        }
      />
      <ShellTabs active={shellTab} onSelect={(tab) => {
        if (modalOpen() || tab === shellTab) return
        setSignaturePopup(undefined)
        function select() {
          if (tab !== 'edit') {
            cancel()
            stamp.cancel()
          }
          if (tab === 'settings') closeScanEditing()
          if (tab === 'compress' || tab === 'settings') setMenu(null)
          if (shellTab === 'settings' && doc) navigateToPage(currentPage)
          if (compressActive && tab !== 'compress') navigateToPage(currentPage)
          setShellTab(tab)
        }
        if (tab === 'compress' && doc && (!signatureState || signed)) {
          void authorizeSignatureChange().then((allowed) => { if (allowed && !modalOpen()) select() })
        } else select()
      }}>
        {shellTab === 'settings' ? <SettingsView /> : compressActive ? (
          <CompressToolbar state={compression} canSave={doc !== null} onSave={() => void onSaveCompressed()} />
        ) : shellTab === 'pages' ? (
          <PagesToolbar hasDoc={doc !== null && !editing && !viewing} onPageAction={(action) => void runPageAction(action)} />
        ) : shellTab === 'edit' ? (
          <EditToolbar
            hasDoc={doc !== null}
            editing={editing || creating}
            readOnly={viewing}
            boxTool={text.boxTool}
            onToggleBoxTool={() => { closeScanEditing(); stamp.cancel(); markup.cancel(); images.cancel(); forms.setFilling(false); text.toggleBoxTool() }}
            markupTool={markup.tool}
            onMarkupTool={(tool) => {
              if (editLocked()) return
              closeScanEditing()
              stamp.cancel()
              images.cancel()
              forms.setFilling(false)
              if (text.boxTool) text.toggleBoxTool()
              markup.toggle(tool)
            }}
            markupColor={markup.drawing ? markup.color : undefined}
            onMarkupColor={markup.setColor}
            shapeWidth={markup.shapeWidth}
            onShapeWidth={markup.setShapeWidth}
            shapeFill={markup.shapeFill}
            onShapeFill={markup.setShapeFill}
            onInsertImage={(file) => {
              if (editLocked()) return
              closeScanEditing()
              stamp.cancel()
              markup.cancel()
              forms.setFilling(false)
              if (text.boxTool) text.toggleBoxTool()
              void images.chooseFile(file)
            }}
            hasForm={forms.hasForm}
            fillingForm={forms.filling}
            onFillForm={() => {
              if (editLocked()) return
              closeScanEditing()
              if (forms.filling) return forms.setFilling(false)
              stamp.cancel()
              markup.cancel()
              images.cancel()
              if (text.boxTool) text.toggleBoxTool()
              forms.setFilling(true)
            }}
            highlightFields={forms.highlight}
            onHighlightFields={() => forms.setHighlight(!forms.highlight)}
            signatureMenuOpen={!!signatureMenu && !editing}
            onSignatureMenu={(anchor) => {
              if (docId === null || editLocked() || modalOpen()) return
              const { left, bottom } = anchor.getBoundingClientRect()
              setSignaturePopup(signatureMenu ? undefined : { doc: docId, anchor, x: left, y: bottom })
            }}
            ocrUnavailable={ocrUnavailable}
            onMakeSearchable={scanEligible.length || ocrOpen || (ocrUnavailable && hasScanPages) ? openSearchable : undefined}
            onEditScan={(scanOpen || canEditScan || (ocrUnavailable && hasScanPages)) && searchable.status.kind !== 'running'
              && searchable.status.kind !== 'committing' ? () => openScanEditing(true) : undefined}
            editor={text.editor}
            families={text.families}
          />
        ) : (
          <FileToolbar
            hasDoc={doc !== null}
            editing={editing || creating}
            onNew={onNew}
            onOpen={onOpen}
            onCloseDocument={() => void closeCurrentDocument()}
            onSave={onSave}
            onSaveAs={onSaveAs}
            onPrint={onPrint}
            onConvert={openConversion}
            onCertificate={() => { if (!editing && !editLocked() && !replacementPending.current) setSigningDialog('certificate') }}
            onSignatures={() => setSigningDialog('info')}
            certificateDisabled={doc?.encrypted ? 'Encrypted PDFs cannot be signed with a certificate.'
              : signed ? 'This PDF already has a certificate signature.'
              : doc && doc.pages.length === 0 ? 'The PDF needs at least one page.'
              : signatureState?.kind === 'unreadable' ? 'The signature status could not be determined.'
              : signatureState === undefined ? 'Checking signature status…' : undefined}
          />
        )}
      </ShellTabs>
      {signatureMenu && !editing && <MenuPopup
        x={signatureMenu.x}
        y={signatureMenu.y}
        anchor={signatureMenu.anchor}
        scrollable
        label="Signatures"
        items={[
          { id: 'new', label: 'Add new signature…' },
          ...library.signatures.map((signature) => ({ id: `saved:${signature.id}`, label: signature.name })),
          ...(library.loading ? [{ id: 'loading', label: 'Loading signatures…', disabled: true }] : []),
          { id: 'manage', label: 'Manage saved signatures…' },
        ]}
        onClose={() => setSignaturePopup(undefined)}
        onSelect={(id) => {
          if (editLocked() || modalOpen()) return
          closeScanEditing()
          if (id === 'new') setSigningDialog('stamp')
          else if (id === 'manage') setSigningDialog('library')
          else {
            const signature = library.signatures.find((entry) => `saved:${entry.id}` === id)
            if (signature) startSignaturePlacement(signature)
          }
        }}
      />}
      {suggestSearchable && (
        <section className="banner scan-suggestion" aria-label="Scanned page">
          <span>Make this scanned page searchable to find, select, and copy text.</span>
          <div>
            <button type="button" onClick={openSearchable}>Make searchable…</button>
            <button type="button" onClick={() => setDismissedScanSuggestion(docId)}
              aria-label="Dismiss scan suggestion">Dismiss</button>
          </div>
        </section>
      )}
      {ocrOpen && <SearchablePanel
        pages={scanEligible}
        currentPage={currentPage}
        status={searchable.status}
        allowFast
        disabled={editing || viewing || creating}
        onStart={(pages, fast, maxDpi) => {
          if (ocrUnavailable) return
          if (!editing && !viewing && !editLocked() && !modalOpen()) void searchable.start(pages, [], fast ? 'fast' : 'accurate', maxDpi)
        }}
        onCancel={searchable.cancel}
        onClose={() => {
          searchable.cancel()
          setOcrRequest(undefined)
        }}
      />}
      {scanOpen && !editing && (scanEditing.prepared ? <div className="banner">
        <span role="status">Choose a recognized line to edit.</span>
        <button type="button" onClick={closeScanEditing}>Close</button>
      </div> : <SearchablePanel
        editScan
        pages={canEditScan ? [currentPage] : []}
        currentPage={currentPage}
        status={scanEditing.status}
        disabled={creating}
        onStart={() => {
          if (!editLocked() && !modalOpen()) void scanEditing.start()
        }}
        onCancel={scanEditing.cancel}
        onClose={closeScanEditing}
      />)}
      {!ocrOpen && searchable.status.kind === 'running' && <div className="banner" role="status">
        <span>Recognizing scanned pages…</span>
        <button type="button" onClick={searchable.cancel}>Cancel recognition</button>
      </div>}
      {!ocrOpen && searchable.status.kind === 'complete' && <div className="banner" role="status">
        Made {searchable.status.pages} {searchable.status.pages === 1 ? 'page' : 'pages'} searchable.
      </div>}
      {!ocrOpen && searchable.status.kind === 'error' && <div className="banner" role="status">{searchable.status.message}</div>}
      {text.status}
      {banner && (
        <div className="banner" role="status">
          <span>{banner}</span>
          <button type="button" aria-label="Dismiss" onClick={() => setBanner(null)}>
            ×
          </button>
        </div>
      )}
      {doc && (viewing || forms.filling) && <FormBanner info={forms.info} filling={forms.filling} onFill={fillForm} />}
      {shellTab !== 'settings' && (doc ? (
        <div className="main" ref={viewerRef}>
          <Sidebar
            collapsed={sidebarCollapsed}
            tab={tab}
            onTab={setTab}
            pages={
              <Thumbnails
                doc={doc}
                currentPage={currentPage}
                selected={selected}
                onSelect={navigateToPage}
                onSelectionChange={setSelected}
                canEditPages={!editing && !viewing && !compressActive && !creating}
                onMove={(pages, to) => void onMove(pages, to)}
                onRotate={(page, direction) => void runPageAction(direction, page)}
                onAdd={(action) => void runPageAction(action, doc.pages.length - 1)}
                onContextMenu={onThumbContextMenu}
                onDelete={() => void runPageAction('delete')}
                externalDropBefore={drop.stripBefore}
              />
            }
            outline={
              <Outline
                key={doc.id}
                items={outline}
                onNavigate={navigateToPage}
              />
            }
          />
          {compressActive ? (
            <div className="compress-workspace">
              <CompressSummary
                result={compressedResult}
                progress={compression.progress}
                running={compressRunning}
                stale={compressStale}
                showByteLimit={compression.mode === 'maxSize'}
                onTrySmallerCopy={compression.canTrySmallerCopy ? compression.trySmallerCopy : undefined}
                onUseNormalCompression={compression.smallerCopy ? compression.useNormalCompression : undefined}
              />
              <CompareView
                original={doc}
                compressed={compressedResult?.preview ?? null}
                zoom={zoom}
                page={currentPage}
                onPage={navigateToPage}
                activeHit={hits[activeHit]}
                progressText={compressRunning ? compressProgressText(compression.progress, compression.smallerCopy) : undefined}
              />
            </div>
          ) : (
            <PageView
              doc={doc}
              zoom={zoom}
              hits={hits}
              activeHit={activeHit}
              scrollToPage={jump?.page}
              scrollNonce={jump?.n}
              onPageChange={setCurrentPage}
              renderOverlay={(page, scale) => <>
                {images.render(page, scale, !markup.active && !stamp.active && !forms.filling && !text.boxTool && !scanOpen, markup.clearSelection)}
                {!stamp.active && !markup.active && !forms.filling && !images.active && text.renderOverlay?.(page, scale)}
                {!text.boxTool && !markup.active && stamp.render(page, scale)}
                {markup.render(page, scale, Math.abs(page - currentPage) <= 1
                  && !editing && !text.boxTool && !scanOpen && !stamp.active && !forms.filling && !images.active, images.cancel)}
                {forms.render(page, scale)}
              </>}
              key={`${doc.id}`}
            />
          )}
          {text.textMode && !compressActive && (
            <FormatPanel
              frame={text.activeFrame}
              onFrame={text.setFrame}
              collapsed={formatPanelCollapsed}
              onToggle={() => setFormatPanelCollapsed((collapsed) => !collapsed)}
            />
          )}
        </div>
      ) : (
        <p className="empty">Open a PDF (⌘O) or create a new one (⌘N).</p>
      ))}
      {doc && shellTab !== 'settings' && (
        <StatusBar
          page={currentPage}
          pageCount={doc.pages.length}
          zoom={zoom}
          words={text.editor ? countWords(text.editor.getText()) : null}
          dirty={doc.dirty}
          busy={compressRunning ? 'Compressing…' : null}
          signature={signed && signatureState.signatures[0]
            ? `${doc.dirty ? 'Saved PDF · ' : ''}${signatureLabel(signatureState.signatures[0])}` : undefined}
        />
      )}
      {menu && doc && !editing && (
        <PageMenu x={menu.x} y={menu.y} onAction={(a) => void runPageAction(a)} onClose={() => setMenu(null)} />
      )}
      {doc && signingDialog === 'stamp' && <SignatureDialog onSave={library.save} onUse={startSignaturePlacement}
        onClose={() => setSigningDialog(undefined)} />}
      {doc && signingDialog === 'library' && <SignaturePicker {...library} onPick={startSignaturePlacement} onRemove={library.remove}
        onClose={() => setSigningDialog(undefined)} />}
      {doc && signingDialog === 'certificate' && <CertificateDialog doc={doc} currentPage={currentPage}
        signatures={library.signatures} onSign={signCopy} onClose={() => setSigningDialog(undefined)} />}
      {doc && signingDialog === 'info' && <SignedBanner state={signatureState ?? { kind: 'unreadable' }} original={doc.dirty}
        onClose={() => setSigningDialog(undefined)} />}
      {showNew && <NewDocumentDialog busy={creating} onCreate={(request) => void onCreate(request)}
        onCancel={() => { if (!creating) setShowNew(false) }} />}
      {conversion && doc?.id === conversion.source.id && <ConversionDialog
        pageCount={conversion.source.pages.length} currentPage={conversion.page} selected={conversion.selected}
        onClose={(applied) => void closeConversion(applied)}
        onDirtyChange={(dirty) => { conversionDirty.current = dirty }}
        onLoad={(pages) => prepareMarkdown(conversion.source.id, conversion.source.revision, pages)}
        onSave={(pages, format, markdown) => saveConversion(conversion.source, pages, format, markdown)}
        onRebuild={(pages, markdown, replace) => applyConversion(conversion.source, pages, markdown, replace)}
      />}
      {pw && (
        <PasswordDialog
          key={`${pw.purpose}:${pw.path}`}
          fileName={baseName(pw.path)}
          wrongPassword={pw.wrong}
          message={
            pw.purpose === 'insert' ? `To insert pages from ${baseName(pw.path)}, enter its password.` : undefined
          }
          submitLabel={pw.purpose === 'insert' ? 'Insert' : 'Open'}
          onSubmit={(p) =>
            void (pw.purpose === 'insert' && pw.at !== undefined
              ? tryInsert([pw.path, ...(pw.rest ?? [])], pw.at, p)
              : tryOpen(pw.path, p))
          }
          onCancel={() => {
            if (pw.rest?.length) setBanner(`Not inserted: ${pw.rest.map(baseName).join(', ')}.`)
            setPw(null)
          }}
        />
      )}
      {dropChoice && (
        <DropChoiceDialog
          names={dropChoice.paths.map(baseName)}
          onNewWindow={() => void onDropNewWindow(dropChoice.paths)}
          onHere={() => onDropHere(dropChoice.paths)}
          onCancel={() => setDropChoice(null)}
        />
      )}
      {drop.overlay && <DropOverlay label={drop.overlay} />}
      {sheet && <PrintSheet key={sheet.attempt} doc={sheet.doc} onReady={onPrintReady} onPageError={onPrintPageError} />}
    </div>
  )
}
