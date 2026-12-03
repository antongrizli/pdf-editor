import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import type { CompressProgress, SourceOrigin } from '../api/types'
import { CompressSummary } from './CompressSummary'
import { preview } from './fixtures.test-helper'

afterEach(cleanup)

test('met target summary', () => {
  render(<CompressSummary result={preview} progress={null} running={false} stale={false} />)
  for (const text of [
    'Before: 12.0 MB (file on disk)', 'After: 4.9 MB', 'Saved: 59 %',
    'Settings: 150 dpi, JPEG quality 62', 'Target reached.',
  ]) expect(screen.getByText(text)).toBeInTheDocument()
})

test('missed target names the smallest size and the reasons', () => {
  const result = {
    ...preview, targetMet: false,
    report: {
      ...preview.report, bytesAfter: 7654604,
      images: { total: 5, recompressed: 1, kept: 0, skipped: [
        { reason: 'jpeg2000' as const, count: 3 }, { reason: 'cmyk' as const, count: 1 },
      ] },
    },
  }
  render(<CompressSummary result={result} progress={null} running={false} stale={false} />)
  expect(screen.getByText('Could not reach 5.0 MB. The smallest result found is 7.3 MB.')).toBeInTheDocument()
  expect(screen.getByText('4 images could not be recompressed: JPEG 2000: 3, CMYK colour: 1.')).toBeInTheDocument()
})

test('lossless settings line', () => {
  const result = { ...preview, report: { ...preview.report, settings: { ...preview.report.settings, imageDpi: null } } }
  render(<CompressSummary result={result} progress={null} running={false} stale={false} />)
  expect(screen.getByText('Settings: lossless only')).toBeInTheDocument()
})

test('stale line is announced before the new preview is ready', () => {
  render(<CompressSummary result={null} progress={null} running={false} stale />)
  expect(screen.getByRole('status')).toHaveTextContent('The document changed — updating the preview…')
})

test.each<[CompressProgress, string]>([
  [{ stage: 'lossless' }, 'Compressing — removing unused data…'],
  [{ stage: 'rung', index: 2, dpi: 150, quality: 62, imagesDone: 3, imagesTotal: 4 },
    'Compressing — trying 150 dpi, quality 62 (3/4 images)…'],
  [{ stage: 'rasterize', page: 2 }, 'Making a smaller copy — converting page 3 to an image…'],
  [{ stage: 'refine', dpi: 150, quality: 65 }, 'Compressing — fine-tuning quality 65…'],
])('progress lines for %o', (progress, text) => {
  render(<CompressSummary result={null} progress={progress} running stale={false} />)
  expect(screen.getByRole('status')).toHaveTextContent(text)
})

test.each<[SourceOrigin, string]>([
  ['file', '(file on disk)'],
  ['unsavedEdits', '(current edits, not saved yet)'],
  ['newDocument', '(new document, not saved yet)'],
  ['changedOnDisk', '(file changed on disk — using the open document)'],
])('origin suffixes for %s', (origin, suffix) => {
  render(<CompressSummary result={{ ...preview, origin }} progress={null} running={false} stale={false} />)
  expect(screen.getByText(`Before: 12.0 MB ${suffix}`)).toBeInTheDocument()
})

test('smaller-copy action explains the consequences before triggering a new preview', () => {
  const trySmallerCopy = vi.fn()
  const result = { ...preview, targetMet: false }
  render(<CompressSummary result={result} progress={null} running={false} stale={false} onTrySmallerCopy={trySmallerCopy} />)
  const button = screen.getByRole('button', { name: 'Try smaller copy' })
  expect(button).toHaveAccessibleDescription(/searchable and selectable text.*fine print.*accessibility tags.*screen reader navigation/i)
  expect(trySmallerCopy).not.toHaveBeenCalled()
  fireEvent.click(button)
  expect(trySmallerCopy).toHaveBeenCalledOnce()
})

test('smaller-copy result shows the pages turned into images and the exact byte limit', () => {
  const result = {
    ...preview, target: 1048576, targetMet: false, rasterizedPages: [2, 0],
    accessibilityTagsRemoved: true, report: { ...preview.report, bytesAfter: 1048577 },
  }
  render(<CompressSummary result={result} progress={null} running={false} stale={false} showByteLimit />)
  expect(screen.getByText(/pages converted to images.*1, 3/i)).toBeInTheDocument()
  expect(screen.getByText(/accessibility tags were removed/i)).toBeInTheDocument()
  expect(screen.getByText(/upload limit missed.*1,048,577 bytes.*1,048,576 bytes/i)).toBeInTheDocument()
})
