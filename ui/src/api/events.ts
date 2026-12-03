import { getCurrentWindow } from '@tauri-apps/api/window'

// Payloads of the drop events Rust emits to this window (src-tauri/src/drop.rs). Positions are
// CSS px in the window. Tauri's own `tauri://drag-*` events also reach the page with raw,
// ungranted paths: they are never listened to. Only `drop-files` carries paths, and Rust has
// granted every one of them before emitting it.
export interface DropPoint {
  x: number
  y: number
}

export interface DropEnter extends DropPoint {
  pdfCount: number
  tooMany: boolean
}

export interface DropFiles extends DropPoint {
  paths: string[]
  rejected: number
  tooMany: boolean
}

export interface DropHandlers {
  enter(e: DropEnter): void
  over(p: DropPoint): void
  leave(): void
  drop(e: DropFiles): void
}

/** Listens to this window's drop events; resolves to one function that stops all four. */
export async function listenDrop(h: DropHandlers): Promise<() => void> {
  const win = getCurrentWindow()
  const results = await Promise.allSettled([
    win.listen<DropEnter>('drop-enter', (e) => h.enter(e.payload)),
    win.listen<DropPoint>('drop-over', (e) => h.over(e.payload)),
    win.listen<null>('drop-leave', () => h.leave()),
    win.listen<DropFiles>('drop-files', (e) => h.drop(e.payload)),
  ])
  const stops = results.flatMap((r) => (r.status === 'fulfilled' ? [r.value] : []))
  const failed = results.find((r): r is PromiseRejectedResult => r.status === 'rejected')
  const stopAll = () => stops.forEach((stop) => stop())
  if (failed) {
    stopAll()
    throw failed.reason
  }
  return stopAll
}
