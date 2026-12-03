import type { CompressPreview, DocInfo } from '../api/types'

export const source: DocInfo = {
  id: 1, title: 'Form.pdf', path: '/p/Form.pdf',
  pages: [{ index: 0, widthPt: 612, heightPt: 792, rotationDeg: 0 }],
  encrypted: false, revision: 1, dirty: false, canUndo: false, canRedo: false,
}

export const preview: CompressPreview = {
  preview: { ...source, id: 2, path: null, revision: 0 },
  sourceRevision: 1,
  origin: 'file',
  report: {
    bytesBefore: 12582912, bytesAfter: 5138022,
    steps: [],
    images: { total: 1, recompressed: 1, kept: 0, skipped: [] },
    settings: { imageDpi: 150, jpegQuality: 62, stripMetadata: true, removeUnused: true, recompressStreams: true },
  },
  target: 5242880,
  targetMet: true,
}
