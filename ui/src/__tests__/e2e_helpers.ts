import type { Channel } from '@tauri-apps/api/core'
import { vi } from 'vitest'
import type { DocInfo, PageInfo } from '../api/types'

export function isStrictE2E(): boolean {
  return import.meta.env.PDF_EDITOR_E2E_STRICT === '1'
}

export type DocInfoWithPageRevisions = DocInfo & { pageRevisions?: number[] }

export function makePageInfo(index: number, overrides: Partial<PageInfo> = {}): PageInfo {
  return {
    index,
    widthPt: 612,
    heightPt: 792,
    rotationDeg: 0,
    ...overrides,
  }
}

export function makePages(
  count: number,
  dims?: (index: number) => Partial<PageInfo>,
): PageInfo[] {
  return Array.from({ length: count }, (_, index) =>
    makePageInfo(index, dims ? dims(index) : undefined),
  )
}

export function makeDocInfo(
  overrides: Partial<DocInfoWithPageRevisions> = {},
): DocInfoWithPageRevisions {
  const pages = overrides.pages ?? makePages(3)
  const base: DocInfoWithPageRevisions = {
    id: 1,
    path: '/tmp/e2e.pdf',
    title: 'e2e.pdf',
    pages,
    encrypted: false,
    revision: 1,
    dirty: false,
    canUndo: false,
    canRedo: false,
  }
  return {
    ...base,
    ...overrides,
    pages,
  }
}

export function getPageRevision(doc: DocInfoWithPageRevisions, page: number): number {
  return doc.pageRevisions?.[page] ?? doc.revision
}

export interface TauriInternalsMock {
  callbacks: Map<number, (payload: unknown) => void>
  transformCallback: (cb?: (response: unknown) => void, once?: boolean) => number
  unregisterCallback: (id: number) => void
  sendChannel: <T>(channel: Channel<T>, index: number, message: T) => void
  endChannel: <T>(channel: Channel<T>, index: number) => void
}

export function installTauriInternalsMock(): TauriInternalsMock {
  let nextId = 1
  const callbacks = new Map<number, (payload: unknown) => void>()

  const unregisterCallback = (id: number) => {
    callbacks.delete(id)
  }

  const transformCallback = (cb?: (response: unknown) => void, once = false): number => {
    const id = nextId++
    callbacks.set(id, (payload: unknown) => {
      if (once) callbacks.delete(id)
      cb?.(payload)
    })
    return id
  }

  vi.stubGlobal('__TAURI_INTERNALS__', {
    transformCallback,
    unregisterCallback,
  })

  return {
    callbacks,
    transformCallback,
    unregisterCallback,
    sendChannel<T>(channel: Channel<T>, index: number, message: T) {
      callbacks.get(channel.id)?.({ index, message })
    },
    endChannel<T>(channel: Channel<T>, index: number) {
      callbacks.get(channel.id)?.({ index, end: true })
    },
  }
}

export type InvokeHandler = (args?: Record<string, unknown>) => unknown | Promise<unknown>

export function createInvokeRouter(
  handlers: Record<string, InvokeHandler>,
): (cmd: string, args?: Record<string, unknown>) => Promise<unknown> {
  return async (cmd: string, args?: Record<string, unknown>) => {
    const handler = handlers[cmd]
    if (!handler) {
      throw new Error(`Unexpected unmocked Tauri command: ${cmd}`)
    }
    return await handler(args)
  }
}

export interface ViewportMockController {
  setViewport(w: number, h: number): void
  triggerResize(): void
  scrollWrites: Array<{ el: Element; prop: 'scrollTop' | 'scrollLeft'; value: number }>
  restore(): void
}

export function installDomViewportMocks(
  opts: { width?: number; height?: number; dpr?: number } = {},
): ViewportMockController {
  let width = opts.width ?? 1200
  let height = opts.height ?? 800
  const scrollTopStore = new WeakMap<object, number>()
  const scrollLeftStore = new WeakMap<object, number>()
  const scrollWrites: Array<{ el: Element; prop: 'scrollTop' | 'scrollLeft'; value: number }> = []

  const origScrollTop = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollTop')
  const origScrollLeft = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollLeft')

  Object.defineProperty(HTMLElement.prototype, 'scrollTop', {
    configurable: true,
    get() {
      return scrollTopStore.get(this) ?? 0
    },
    set(value: number) {
      if (this instanceof Element) {
        scrollWrites.push({ el: this, prop: 'scrollTop', value })
      }
      scrollTopStore.set(this, value)
    },
  })

  Object.defineProperty(HTMLElement.prototype, 'scrollLeft', {
    configurable: true,
    get() {
      return scrollLeftStore.get(this) ?? 0
    },
    set(value: number) {
      if (this instanceof Element) {
        scrollWrites.push({ el: this, prop: 'scrollLeft', value })
      }
      scrollLeftStore.set(this, value)
    },
  })

  const cwSpy = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(() => width)
  const chSpy = vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockImplementation(() => height)

  vi.stubGlobal('devicePixelRatio', opts.dpr ?? 1)

  const observers = new Set<{ cb: ResizeObserverCallback; instance: ResizeObserver }>()
  class MockResizeObserver implements ResizeObserver {
    private readonly cb: ResizeObserverCallback
    constructor(cb: ResizeObserverCallback) {
      this.cb = cb
    }
    observe() {
      observers.add({ cb: this.cb, instance: this })
    }
    unobserve() {}
    disconnect() {
      for (const entry of observers) {
        if (entry.instance === this) observers.delete(entry)
      }
    }
  }
  vi.stubGlobal('ResizeObserver', MockResizeObserver)

  return {
    setViewport(w: number, h: number) {
      width = w
      height = h
    },
    triggerResize() {
      for (const entry of observers) {
        entry.cb([], entry.instance)
      }
    },
    scrollWrites,
    restore() {
      cwSpy.mockRestore()
      chSpy.mockRestore()
      if (origScrollTop) {
        Object.defineProperty(HTMLElement.prototype, 'scrollTop', origScrollTop)
      } else {
        delete (HTMLElement.prototype as Partial<HTMLElement>).scrollTop
      }
      if (origScrollLeft) {
        Object.defineProperty(HTMLElement.prototype, 'scrollLeft', origScrollLeft)
      } else {
        delete (HTMLElement.prototype as Partial<HTMLElement>).scrollLeft
      }
      vi.unstubAllGlobals()
    },
  }
}

export function installPointerMocks(): void {
  if (!('PointerEvent' in window)) {
    class PolyfillPointerEvent extends MouseEvent {
      readonly pointerId: number
      constructor(type: string, init?: PointerEventInit) {
        super(type, init)
        this.pointerId = init?.pointerId ?? 1
      }
    }
    Object.defineProperty(window, 'PointerEvent', {
      value: PolyfillPointerEvent,
      configurable: true,
    })
  }
  const proto = Element.prototype as Partial<Element>
  if (!proto.setPointerCapture) {
    Object.assign(Element.prototype, {
      setPointerCapture: () => {},
      releasePointerCapture: () => {},
      hasPointerCapture: () => false,
    })
  }
}

export type ParsedTileOrThumb =
  | {
      kind: 'tile'
      doc: number
      page: number
      scaleMilli: number
      x: number
      y: number
      w: number
      h: number
      ext: 'png' | 'bmp'
      rev: number
      gen: number | null
      prio: string | null
    }
  | {
      kind: 'thumb'
      doc: number
      page: number
      maxPx: number
      ext: 'png' | 'bmp'
      rev: number
      prio: string | null
    }

export function parseTileOrThumbSrc(src: string | null): ParsedTileOrThumb | null {
  if (!src) return null
  const qIdx = src.indexOf('?')
  if (qIdx < 0) return null
  const path = src.slice(0, qIdx)
  const params = new URLSearchParams(src.slice(qIdx + 1))
  const revStr = params.get('r')
  if (!revStr || !/^\d+$/.test(revStr)) return null
  const rev = Number(revStr)

  const genStr = params.get('gen')
  if (genStr !== null && !/^\d+$/.test(genStr)) return null
  const gen = genStr !== null ? Number(genStr) : null
  const prio = params.get('prio')

  const tileMatch = path.match(
    /\/tile\/(\d+)\/(\d+)\/(\d+)\/(\d+)\/(\d+)\/(\d+)\/(\d+)\.(png|bmp)$/,
  )
  if (tileMatch) {
    return {
      kind: 'tile',
      doc: Number(tileMatch[1]),
      page: Number(tileMatch[2]),
      scaleMilli: Number(tileMatch[3]),
      x: Number(tileMatch[4]),
      y: Number(tileMatch[5]),
      w: Number(tileMatch[6]),
      h: Number(tileMatch[7]),
      ext: tileMatch[8] as 'png' | 'bmp',
      rev,
      gen,
      prio,
    }
  }
  const thumbMatch = path.match(/\/thumb\/(\d+)\/(\d+)\/(\d+)\.(png|bmp)$/)
  if (thumbMatch) {
    return {
      kind: 'thumb',
      doc: Number(thumbMatch[1]),
      page: Number(thumbMatch[2]),
      maxPx: Number(thumbMatch[3]),
      ext: thumbMatch[4] as 'png' | 'bmp',
      rev,
      prio,
    }
  }
  return null
}
