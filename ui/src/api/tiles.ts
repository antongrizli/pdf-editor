import type { TileKey } from '../viewer/layout'
import type { DocId } from './types'

export const TILE_PX = 512
export const RENDER_TILE_PX = 1024
export const WHOLE_PAGE_TILE_MAX_PX = 1600

export type TilePriority = 'visible' | 'prefetch' | 'thumb'
export type TileFormat = 'bmp' | 'png'

export interface TileUrlOptions {
  gen?: number
  prio?: TilePriority
  format?: TileFormat
}

export interface ThumbUrlOptions {
  prio?: TilePriority
  format?: TileFormat
}

let tileGenSeq = 0
export function nextTileGen(): number {
  tileGenSeq += 1
  return tileGenSeq
}

export function tileBase(userAgent: string = navigator.userAgent): string {
  return userAgent.includes('Windows') ? 'http://pdftile.localhost' : 'pdftile://localhost'
}

// `?r=<revision>` busts the webview cache after an edit; Rust routes on the path only.
export function tileUrl(
  doc: DocId,
  t: TileKey,
  rev: number,
  base: string = tileBase(),
  opts?: TileUrlOptions,
): string {
  const format = opts?.format ?? 'bmp'
  const params = [`r=${rev}`]
  if (opts?.gen !== undefined) params.push(`gen=${opts.gen}`)
  if (opts?.prio !== undefined) params.push(`prio=${opts.prio}`)
  return `${base}/tile/${doc}/${t.page}/${t.scaleMilli}/${t.x}/${t.y}/${t.w}/${t.h}.${format}?${params.join('&')}`
}

export function thumbUrl(
  doc: DocId,
  page: number,
  maxPx: number,
  rev: number,
  base: string = tileBase(),
  opts?: ThumbUrlOptions,
): string {
  const format = opts?.format ?? 'png'
  const params = [`r=${rev}`]
  if (opts?.prio !== undefined) params.push(`prio=${opts.prio}`)
  return `${base}/thumb/${doc}/${page}/${maxPx}.${format}?${params.join('&')}`
}
