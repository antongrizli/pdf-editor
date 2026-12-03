import { expect, test } from 'vitest'
import type { DropDecision, DropState } from './decideDrop'
import { DROP_COPY, decideDrop, dropBanner, dropInsertAt, overlayLabel } from './decideDrop'

const base: DropState = { hasDoc: false, textMode: false, blockOpen: false, editBusy: false, modalOpen: false }

test.each([
  [{ hasDoc: false, textMode: false, blockOpen: false, editBusy: false, modalOpen: false }, 'open'],
  [{ hasDoc: true,  textMode: false, blockOpen: false, editBusy: false, modalOpen: false }, 'ask'],
  [{ hasDoc: true,  textMode: true,  blockOpen: false, editBusy: false, modalOpen: false }, 'insert'],
  [{ hasDoc: true,  textMode: true,  blockOpen: true,  editBusy: false, modalOpen: false }, 'refuseBlock'],
  [{ hasDoc: true,  textMode: true,  blockOpen: true,  editBusy: true,  modalOpen: false }, 'refuseBusy'],
  [{ hasDoc: false, textMode: false, blockOpen: false, editBusy: false, modalOpen: true  }, 'refuseModal'],
] as [DropState, DropDecision][])('decideDrop(%o) is %s', (s, d) => expect(decideDrop(s)).toBe(d))

test('every state combination follows the precedence modal, busy, no doc, block, text mode, ask', () => {
  for (let bits = 0; bits < 32; bits++) {
    const s: DropState = {
      hasDoc: !!(bits & 1), textMode: !!(bits & 2), blockOpen: !!(bits & 4), editBusy: !!(bits & 8), modalOpen: !!(bits & 16),
    }
    const expected: DropDecision = s.modalOpen ? 'refuseModal'
      : s.editBusy ? 'refuseBusy'
        : !s.hasDoc ? 'open'
          : s.blockOpen ? 'refuseBlock'
            : s.textMode ? 'insert'
              : 'ask'
    expect(decideDrop(s), JSON.stringify(s)).toBe(expected)
  }
})

test('a modal wins over everything, even with no document', () => {
  expect(decideDrop({ ...base, modalOpen: true, editBusy: true, blockOpen: true })).toBe('refuseModal')
})

test('overlay labels', () => {
  expect(overlayLabel({ pdfCount: 2, tooMany: false, x: 0, y: 0 }, 'ask')).toBe('Drop PDF to open')
  expect(overlayLabel({ pdfCount: 1, tooMany: false, x: 0, y: 0 }, 'open')).toBe('Drop PDF to open')
  expect(overlayLabel({ pdfCount: 1, tooMany: false, x: 0, y: 0 }, 'insert')).toBe('Drop PDF to insert pages')
  expect(overlayLabel({ pdfCount: 0, tooMany: false, x: 0, y: 0 }, 'open')).toBe('Only PDF files can be dropped')
  expect(overlayLabel({ pdfCount: 0, tooMany: true, x: 0, y: 0 }, 'open')).toBe('Drop at most 10 files at a time.')
  expect(overlayLabel({ pdfCount: 0, tooMany: true, x: 0, y: 0 }, 'insert')).toBe('Drop at most 10 files at a time.')
})

test('a refused drag says why in the overlay', () => {
  const e = { pdfCount: 1, tooMany: false, x: 0, y: 0 }
  expect(overlayLabel(e, 'refuseBlock')).toBe('Finish or cancel the text edit, then drop the file again.')
  expect(overlayLabel(e, 'refuseBusy')).toBe('An edit is still being applied — drop the file again in a moment.')
  expect(overlayLabel(e, 'refuseModal')).toBe('Close the open dialog, then drop the file again.')
})

test('drop banners', () => {
  const f = (paths: string[], rejected: number, tooMany = false) => ({ paths, rejected, tooMany, x: 0, y: 0 })
  expect(dropBanner(f([], 0, true), 'open')).toBe('Drop at most 10 files at a time.')
  expect(dropBanner(f([], 0, true), 'refuseModal')).toBe('Drop at most 10 files at a time.')
  expect(dropBanner(f([], 2), 'open')).toBe('Only PDF files can be dropped.')
  expect(dropBanner(f([], 2), 'refuseBlock')).toBe('Only PDF files can be dropped.')
  expect(dropBanner(f(['/a.pdf'], 1), 'open')).toBe('Items that are not PDF files were ignored.')
  expect(dropBanner(f(['/a.pdf'], 1), 'insert')).toBe('Items that are not PDF files were ignored.')
  expect(dropBanner(f(['/a.pdf'], 1), 'refuseBlock')).toBe('Finish or cancel the text edit, then drop the file again.')
  expect(dropBanner(f(['/a.pdf'], 0), 'refuseBlock')).toBe('Finish or cancel the text edit, then drop the file again.')
  expect(dropBanner(f(['/a.pdf'], 0), 'refuseBusy')).toBe('An edit is still being applied — drop the file again in a moment.')
  expect(dropBanner(f(['/a.pdf'], 0), 'refuseModal')).toBe('Close the open dialog, then drop the file again.')
  for (const d of ['open', 'ask', 'insert'] as const) expect(dropBanner(f(['/a.pdf', '/b.pdf'], 0), d)).toBeNull()
})

test('the copy table holds the exact strings', () => {
  expect(DROP_COPY).toEqual({
    overlayOpen: 'Drop PDF to open',
    overlayInsert: 'Drop PDF to insert pages',
    overlayNoPdf: 'Only PDF files can be dropped',
    tooMany: 'Drop at most 10 files at a time.',
    noPdf: 'Only PDF files can be dropped.',
    someIgnored: 'Items that are not PDF files were ignored.',
    refuseBlock: 'Finish or cancel the text edit, then drop the file again.',
    refuseBusy: 'An edit is still being applied — drop the file again in a moment.',
    refuseModal: 'Close the open dialog, then drop the file again.',
  })
})

test.each([
  [null, 4, 4],
  [0, 4, 0],
  [2, 4, 2],
  [4, 4, 4],
  [9, 4, 4],
  [-1, 4, 0],
  [null, 0, 0],
] as [number | null, number, number][])('dropInsertAt(%o, %i) is %i', (before, pages, at) =>
  expect(dropInsertAt(before, pages)).toBe(at))
