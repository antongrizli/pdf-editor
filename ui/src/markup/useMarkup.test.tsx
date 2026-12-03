import { useState } from 'react'
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import type { AnnotationInfo, DocInfo } from '../api/types'
import { useMarkup } from './useMarkup'
import { MARKUP_COLORS } from './markupTools'
import { addShape, deleteAnnotation, listAnnotations } from '../api/ipc'

vi.mock('../api/ipc', () => ({ selectText: vi.fn(), addMarkup: vi.fn(), addShape: vi.fn(), listAnnotations: vi.fn(), deleteAnnotation: vi.fn() }))

afterEach(() => { cleanup(); vi.unstubAllGlobals() })
const doc = { id: 1, revision: 0, pages: [{ widthPt: 612, heightPt: 792 }] } as unknown as DocInfo
const apply = vi.fn()

test('tools are mutually exclusive and pressing the active one again turns it off', () => {
  const { result } = renderHook(() => useMarkup(doc, true, apply))
  expect(result.current.tool).toBeNull()
  act(() => result.current.toggle('highlight'))
  expect(result.current.tool).toBe('highlight')
  act(() => result.current.toggle('underline'))
  expect(result.current.tool).toBe('underline')
  act(() => result.current.toggle('underline'))
  expect(result.current.tool).toBeNull()
})

test('Escape clears the tool, and a disabled editor clears it too', () => {
  const { result, rerender } = renderHook(({ enabled }) => useMarkup(doc, enabled, apply), { initialProps: { enabled: true } })
  act(() => result.current.toggle('strikeout'))
  fireEvent.keyDown(window, { key: 'Escape' })
  expect(result.current.tool).toBeNull()
  act(() => result.current.toggle('highlight'))
  rerender({ enabled: false })
  expect(result.current.tool).toBeNull()
})

test('each tool starts with its default colour and keeps a colour the user chose', () => {
  const { result } = renderHook(() => useMarkup(doc, true, apply))
  act(() => result.current.toggle('highlight'))
  expect(result.current.color).toEqual(MARKUP_COLORS.highlight)
  act(() => result.current.setColor([120, 230, 100]))
  expect(result.current.color).toEqual([120, 230, 100])
  act(() => result.current.toggle('strikeout'))
  expect(result.current.color).toEqual(MARKUP_COLORS.strikeout)
  act(() => result.current.toggle('highlight'))
  expect(result.current.color).toEqual([120, 230, 100])
})

test('the select tool never offers a drawing colour change to other kinds', () => {
  const { result } = renderHook(() => useMarkup(doc, true, apply))
  act(() => result.current.toggle('select'))
  expect(result.current.tool).toBe('select')
  expect(result.current.drawing).toBe(false)
  act(() => result.current.toggle('highlight'))
  expect(result.current.drawing).toBe(true)
})

test('note, free text and ink have their own default colours and count as colour tools', () => {
  const { result } = renderHook(() => useMarkup(doc, true, apply))
  for (const [tool, color] of [['note', [255, 235, 0]], ['freetext', [0, 0, 0]], ['ink', [220, 0, 0]]] as const) {
    act(() => result.current.toggle(tool))
    expect(result.current.tool).toBe(tool)
    expect(result.current.drawing).toBe(true)
    expect(result.current.color).toEqual(color)
  }
})

test('drawing on two pages leaves only the last shape selected for Delete', async () => {
  vi.stubGlobal('PointerEvent', MouseEvent)
  const twoPages = { ...doc, pages: [doc.pages[0], doc.pages[0]] }
  const marks: AnnotationInfo[][] = [[], []]
  vi.mocked(listAnnotations).mockImplementation(async (_id, page) => [...marks[page]])
  vi.mocked(addShape).mockImplementation(async (_id, page, revision, spec) => {
    marks[page].push({
      id: page + 20, subtype: 'Line', rect: spec.rect, contents: '', editable: true,
      color: spec.stroke, fontSize: null, lineWidth: spec.width, fill: null,
    })
    return { info: { ...twoPages, revision: revision + 1 }, notices: [] }
  })
  vi.mocked(deleteAnnotation).mockResolvedValue({ ...twoPages, revision: 3 })
  function Pages() {
    const [activeDoc, setDoc] = useState(twoPages)
    const markup = useMarkup(activeDoc, true, async (edit) => {
      const updated = await edit()
      setDoc(updated)
      return updated
    })
    return <><button onClick={() => markup.toggle('arrow')}>Arrow</button>
      {markup.render(0, 1)}{markup.render(1, 1)}</>
  }
  const { container } = render(<Pages />)
  fireEvent.click(screen.getByRole('button', { name: 'Arrow' }))
  const surfaces = container.querySelectorAll('.shape-gesture')
  for (const [index, surface] of Array.from(surfaces).entries()) {
    fireEvent.pointerDown(surface, { button: 0, clientX: 120, clientY: 100 })
    fireEvent.pointerUp(surface, { clientX: 60, clientY: 60 })
    await waitFor(() => {
      expect(marks[index]).toHaveLength(1)
      expect(surface.parentElement?.querySelector('[aria-pressed="true"]')).toBeTruthy()
    })
  }
  expect(screen.getAllByRole('button', { name: 'Delete annotation' })).toHaveLength(1)
  fireEvent.keyDown(window, { key: 'Delete' })
  await waitFor(() => expect(deleteAnnotation).toHaveBeenCalledExactlyOnceWith(1, 1, 2, 21))
})
