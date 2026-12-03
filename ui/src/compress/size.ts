export const MB = 1048576
export const PERCENT_MIN = 1
export const PERCENT_MAX = 95
export const MB_PRESETS = [5, 10, 20] as const
export const MB_MIN = 0.1
export const MB_MAX = 2048

export function formatSize(bytes: number): string {
  if (bytes < MB) return `${Math.ceil(bytes / 1024)} KB`
  return `${(Math.ceil(bytes * 10 / MB) / 10).toFixed(1)} MB`
}

export function maxBytes(mb: number): number {
  return Math.floor(mb * MB)
}

export function savedPercent(before: number, after: number): number {
  return before > 0 ? Math.max(0, Math.floor((before - after) * 100 / before)) : 0
}

export function compressedName(path: string | null, title: string): string {
  const stem = path === null ? title : path.replace(/\.pdf$/i, '')
  return `${stem} (compressed).pdf`
}
