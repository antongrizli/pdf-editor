import { useId } from 'react'
import type { CompressPreview, CompressProgress, SkipReason, SourceOrigin } from '../api/types'
import { formatSize, savedPercent } from './size'

const SKIP_LABELS: Record<SkipReason, string> = {
  jpeg2000: 'JPEG 2000',
  jbig2: 'JBIG2',
  ccitt: 'CCITT fax',
  otherFilter: 'other format',
  cmyk: 'CMYK colour',
  indexed: 'indexed colour',
  otherColorSpace: 'other colour space',
  bitDepth: 'bit depth',
  masked: 'masked',
  inline: 'inline',
  unplaced: 'not placed on a page',
  tooLarge: 'too large',
  damaged: 'damaged',
}

const ORIGIN_LABELS: Record<SourceOrigin, string> = {
  file: 'file on disk',
  unsavedEdits: 'current edits, not saved yet',
  newDocument: 'new document, not saved yet',
  changedOnDisk: 'file changed on disk — using the open document',
}

export function compressProgressText(progress: CompressProgress | null, smallerCopy = false): string {
  switch (progress?.stage) {
    case 'rung':
      return `Compressing — trying ${progress.dpi} dpi, quality ${progress.quality} (${progress.imagesDone}/${progress.imagesTotal} images)…`
    case 'refine':
      return `Compressing — fine-tuning quality ${progress.quality}…`
    case 'rasterize':
      return `Making a smaller copy — converting page ${progress.page + 1} to an image…`
    default:
      return smallerCopy ? 'Preparing a smaller copy…' : 'Compressing — removing unused data…'
  }
}

export function CompressSummary({
  result, progress, running, stale, showByteLimit = false, onTrySmallerCopy, onUseNormalCompression,
}: {
  result: CompressPreview | null
  progress: CompressProgress | null
  running: boolean
  stale: boolean
  showByteLimit?: boolean
  onTrySmallerCopy?(): void
  onUseNormalCompression?(): void
}) {
  const warningId = useId()
  const showResult = result !== null && !stale && !running
  if (!result && !stale && !running && !onUseNormalCompression) return null

  return (
    <section className="compress-summary">
      {(stale || running || showResult) && <div className="compress-summary-status" role="status">
        {stale && <p>The document changed — updating the preview…</p>}
        {running && <p>{compressProgressText(progress, Boolean(onUseNormalCompression))}</p>}
        {showResult && <ResultLines result={result} showByteLimit={showByteLimit} />}
      </div>}
      {showResult && onTrySmallerCopy && <div className="compress-summary-action">
        <p id={warningId}>
          Converting pages to images removes searchable and selectable text on those pages. Fine print may look softer.
          The copy may also lose accessibility tags, including screen reader navigation.
        </p>
        <button type="button" className="compress-action-button" aria-describedby={warningId} onClick={onTrySmallerCopy}>
          Try smaller copy
        </button>
      </div>}
      {onUseNormalCompression && <button type="button" className="compress-action-button" onClick={onUseNormalCompression}>
        Use normal compression
      </button>}
    </section>
  )
}

const byteCount = new Intl.NumberFormat('en-US')

function ResultLines({ result, showByteLimit }: { result: CompressPreview; showByteLimit: boolean }) {
  const { bytesBefore, bytesAfter, settings, images } = result.report
  const after = formatSize(bytesAfter)
  let outcome = 'Target reached.'
  if (showByteLimit) {
    const actual = `${byteCount.format(bytesAfter)} bytes`
    const limit = `${byteCount.format(result.target)} bytes`
    outcome = result.targetMet
      ? `Upload limit met. Result is ${actual} with a limit of ${limit}.`
      : `Upload limit missed. The smallest result found is ${actual} with a limit of ${limit}.`
  } else if (bytesAfter >= bytesBefore) {
    outcome = "This file can't be made smaller."
  } else if (!result.targetMet) {
    outcome = `Could not reach ${formatSize(result.target)}. The smallest result found is ${after}.`
  }
  const rasterizedPages = result.rasterizedPages?.slice().sort((a, b) => a - b)
  const rasterizedPageList = rasterizedPages?.map((page) => page + 1).join(', ')
  const skippedCount = images.skipped.reduce((total, { count }) => total + count, 0)
  const skipList = images.skipped.map(({ reason, count }) => `${SKIP_LABELS[reason]}: ${count}`).join(', ')

  return <>
    <p>Before: {formatSize(bytesBefore)} ({ORIGIN_LABELS[result.origin]})</p>
    <p className="compress-result-details">
      <span>After: {after}</span>
      <span>Saved: {savedPercent(bytesBefore, bytesAfter)} %</span>
      <span>Settings: {settings.imageDpi === null ? 'lossless only' : `${settings.imageDpi} dpi, JPEG quality ${settings.jpegQuality}`}</span>
    </p>
    <p>{outcome}</p>
    {rasterizedPageList && <p>Pages converted to images: {rasterizedPageList}. Text on these pages is no longer searchable or selectable.</p>}
    {result.accessibilityTagsRemoved && <p>Accessibility tags were removed from this copy.</p>}
    {skippedCount > 0 && <p>{skippedCount} images could not be recompressed: {skipList}.</p>}
  </>
}
