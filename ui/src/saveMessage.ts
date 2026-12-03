import type { SaveOutcome } from './api/types'

const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p

/** Banner text after a successful save; always non-empty so the user gets feedback. */
export function saveMessage(o: Pick<SaveOutcome, 'encryptionDropped' | 'backup'>): string {
  const msgs: string[] = []
  if (o.encryptionDropped) msgs.push('Saved without password protection.')
  if (o.backup) msgs.push(`Saved. Original kept as ${baseName(o.backup)}`)
  return msgs.length ? msgs.join(' ') : 'Saved.'
}

export function compressSavedMessage(o: SaveOutcome): string {
  return [
    o.encryptionDropped && 'Saved without password protection.',
    `Compressed copy saved as ${baseName(o.path)}.`,
  ].filter(Boolean).join(' ')
}
