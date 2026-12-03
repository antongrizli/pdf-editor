import { expect, test } from 'vitest'
import { nextTileGen, RENDER_TILE_PX, thumbUrl, TILE_PX, tileBase, tileUrl, WHOLE_PAGE_TILE_MAX_PX } from './tiles'

test('tile constants and monotonic gen sequence', () => {
  expect(TILE_PX).toBe(512)
  expect(RENDER_TILE_PX).toBe(1024)
  expect(WHOLE_PAGE_TILE_MAX_PX).toBe(1600)
  const g1 = nextTileGen()
  const g2 = nextTileGen()
  const g3 = nextTileGen()
  expect(g1).toBeGreaterThan(0)
  expect(g2).toBe(g1 + 1)
  expect(g3).toBe(g2 + 1)
})

test('tile urls', () => {
  expect(tileBase('Mozilla/5.0 (Macintosh)')).toBe('pdftile://localhost')
  expect(tileBase('Mozilla/5.0 (Windows NT 10.0)')).toBe('http://pdftile.localhost')
  const key = { page: 2, scaleMilli: 1500, x: 512, y: 0, w: 512, h: 256 }
  expect(tileUrl(7, key, 3, 'pdftile://localhost')).toBe(
    'pdftile://localhost/tile/7/2/1500/512/0/512/256.bmp?r=3',
  )
  expect(tileUrl(7, key, 3, 'pdftile://localhost', { format: 'png' })).toBe(
    'pdftile://localhost/tile/7/2/1500/512/0/512/256.png?r=3',
  )
  expect(tileUrl(7, key, 3, 'pdftile://localhost', { gen: 4, prio: 'visible' })).toBe(
    'pdftile://localhost/tile/7/2/1500/512/0/512/256.bmp?r=3&gen=4&prio=visible',
  )
  expect(tileUrl(7, key, 3, 'pdftile://localhost', { gen: 5, prio: 'prefetch' })).toBe(
    'pdftile://localhost/tile/7/2/1500/512/0/512/256.bmp?r=3&gen=5&prio=prefetch',
  )
  expect(thumbUrl(7, 0, 160, 3, 'pdftile://localhost')).toBe('pdftile://localhost/thumb/7/0/160.png?r=3')
  expect(thumbUrl(7, 0, 160, 3, 'pdftile://localhost', { format: 'bmp', prio: 'thumb' })).toBe(
    'pdftile://localhost/thumb/7/0/160.bmp?r=3&prio=thumb',
  )
})
