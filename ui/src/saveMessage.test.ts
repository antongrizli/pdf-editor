import { expect, test } from 'vitest'
import { compressSavedMessage, saveMessage } from './saveMessage'

test('plain save says Saved.', () => {
  expect(saveMessage({ encryptionDropped: false, backup: null })).toBe('Saved.')
})
test('backup is named by its file name', () => {
  expect(saveMessage({ encryptionDropped: false, backup: '/a/b/doc.pdf.bak' })).toBe(
    'Saved. Original kept as doc.pdf.bak',
  )
})
test('dropped encryption is reported', () => {
  expect(saveMessage({ encryptionDropped: true, backup: null })).toBe('Saved without password protection.')
})

test.each([
  [false, 'Compressed copy saved as Form (compressed).pdf.'],
  [true, 'Saved without password protection. Compressed copy saved as Form (compressed).pdf.'],
])('compressed copy reports the destination and dropped encryption (%s)', (encryptionDropped, message) => {
  expect(compressSavedMessage({ path: '/x/Form (compressed).pdf', backup: null, encryptionDropped })).toBe(message)
})
