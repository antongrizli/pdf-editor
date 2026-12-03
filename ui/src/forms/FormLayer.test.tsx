import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { DocInfo, FormFieldInfo } from '../api/types'
import FormLayer from './FormLayer'
import { listFormFields, setFieldValue } from '../api/ipc'

vi.mock('../api/ipc', () => ({ listFormFields: vi.fn(), setFieldValue: vi.fn(), getFormInfo: vi.fn() }))

const doc = { id: 1, revision: 4, pages: [{ widthPt: 612, heightPt: 792 }] } as unknown as DocInfo
const apply = vi.fn(async (edit: () => Promise<DocInfo>) => edit())

function field(over: Partial<FormFieldInfo>): FormFieldInfo {
  return {
    field: 10, widget: 11, name: 'name', kind: 'text', rect: { x: 100, y: 100, w: 200, h: 20 },
    value: { kind: 'text', text: '' }, options: [], onState: null, readOnly: false, required: false,
    multiline: false, password: false, comb: false, maxLen: null, align: 0, multiSelect: false,
    editable: false, tab: 0, ...over,
  }
}

beforeEach(() => {
  vi.mocked(setFieldValue).mockResolvedValue(doc)
  apply.mockClear()
  apply.mockImplementation(async (edit) => edit())
})
afterEach(() => { cleanup(); vi.clearAllMocks() })

async function show(fields: FormFieldInfo[], props: { highlight?: boolean; interactive?: boolean } = {}) {
  vi.mocked(listFormFields).mockResolvedValue(fields)
  const view = render(<FormLayer doc={doc} page={0} scale={2} highlight={props.highlight ?? false} interactive={props.interactive ?? true} applyEdit={apply as never} />)
  await waitFor(() => expect(listFormFields).toHaveBeenCalledWith(1, 0, 4))
  return view
}

test('a text field commits on blur, once, at its own rectangle', async () => {
  const { container } = await show([field({})])
  const box = await screen.findByRole('textbox', { name: 'name' })
  expect(box.closest('.form-widget')).toHaveStyle({ left: '200px', top: '200px', width: '400px', height: '40px' })
  await userEvent.type(box, 'Anna')
  await userEvent.tab()
  expect(setFieldValue).toHaveBeenCalledTimes(1)
  expect(setFieldValue).toHaveBeenCalledWith(1, 0, 4, { field: 10, value: { kind: 'text', text: 'Anna' } })
  expect(apply).toHaveBeenCalledTimes(1)
  expect(container.querySelector('.form-layer')).not.toBeNull()
})

test('Enter commits a single-line field and a following blur does not send it again', async () => {
  await show([field({})])
  const box = await screen.findByRole('textbox', { name: 'name' })
  await userEvent.type(box, 'x{Enter}')
  expect(setFieldValue).toHaveBeenCalledTimes(1)
  fireEvent.blur(box)
  expect(setFieldValue).toHaveBeenCalledTimes(1)
})

test('in a multi-line field Enter adds a line and ⌘Enter commits', async () => {
  await show([field({ multiline: true })])
  const box = await screen.findByRole('textbox', { name: 'name' })
  await userEvent.type(box, 'a{Enter}b')
  expect(setFieldValue).not.toHaveBeenCalled()
  expect(box).toHaveValue('a\nb')
  fireEvent.keyDown(box, { key: 'Enter', metaKey: true })
  await waitFor(() => expect(setFieldValue).toHaveBeenCalledWith(1, 0, 4, { field: 10, value: { kind: 'text', text: 'a\nb' } }))
})

test('Escape reverts the typed text and sends nothing', async () => {
  await show([field({ value: { kind: 'text', text: 'old' } })])
  const box = await screen.findByRole('textbox', { name: 'name' })
  await userEvent.type(box, 'new')
  fireEvent.keyDown(box, { key: 'Escape' })
  expect(box).toHaveValue('old')
  fireEvent.blur(box)
  expect(setFieldValue).not.toHaveBeenCalled()
})

test('a checkbox sends its new state when clicked', async () => {
  await show([field({ kind: 'checkbox', name: 'agree', value: { kind: 'checked', on: false }, onState: 'Yes' })])
  await userEvent.click(await screen.findByRole('checkbox', { name: 'agree' }))
  expect(setFieldValue).toHaveBeenCalledWith(1, 0, 4, { field: 10, value: { kind: 'checked', on: true } })
})

test('radio buttons show the group value and send the export of the clicked one', async () => {
  await show([
    field({ kind: 'radio', name: 'pick', widget: 11, onState: 'A', value: { kind: 'choice', values: ['A'] }, rect: { x: 10, y: 10, w: 16, h: 16 } }),
    field({ kind: 'radio', name: 'pick', widget: 12, onState: 'B', value: { kind: 'choice', values: ['A'] }, rect: { x: 40, y: 10, w: 16, h: 16 } }),
  ])
  const [a, b] = await screen.findAllByRole('radio')
  expect(a).toBeChecked()
  expect(b).not.toBeChecked()
  await userEvent.click(b)
  expect(setFieldValue).toHaveBeenCalledWith(1, 0, 4, { field: 10, value: { kind: 'choice', values: ['B'] } })
})

test('a dropdown lists labels and sends the export value', async () => {
  await show([field({ kind: 'combo', name: 'country', value: { kind: 'choice', values: [] },
    options: [{ export: 'pl', label: 'Poland' }, { export: 'de', label: 'Germany' }] })])
  const select = await screen.findByRole('combobox', { name: 'country' })
  expect(within(select).getByRole('option', { name: 'Poland' })).toBeInTheDocument()
  await userEvent.selectOptions(select, 'Germany')
  expect(setFieldValue).toHaveBeenCalledWith(1, 0, 4, { field: 10, value: { kind: 'choice', values: ['de'] } })
})

test('a multi-select list sends every chosen export', async () => {
  await show([field({ kind: 'list', name: 'colours', multiSelect: true, value: { kind: 'choice', values: [] },
    options: [{ export: 'r', label: 'Red' }, { export: 'g', label: 'Green' }, { export: 'b', label: 'Blue' }] })])
  const list = await screen.findByRole('listbox', { name: 'colours' })
  await userEvent.selectOptions(list, ['Red', 'Blue'])
  expect(setFieldValue).toHaveBeenLastCalledWith(1, 0, 4, { field: 10, value: { kind: 'choice', values: ['r', 'b'] } })
})

test('read-only fields are disabled and signature and push buttons are inert', async () => {
  await show([
    field({ name: 'locked', readOnly: true }),
    field({ kind: 'signature', name: 'sign', widget: 12 }),
    field({ kind: 'pushbutton', name: 'go', widget: 13 }),
  ])
  expect(await screen.findByRole('textbox', { name: 'locked' })).toBeDisabled()
  expect(screen.getByLabelText('Signature field sign')).toBeInTheDocument()
  expect(screen.getByLabelText('Button go')).toBeInTheDocument()
  expect(screen.queryByRole('textbox', { name: 'sign' })).toBeNull()
})

test('the tab order follows the tab rank, not the list order', async () => {
  await show([
    field({ name: 'third', widget: 11, tab: 2 }),
    field({ name: 'first', widget: 12, tab: 0 }),
    field({ name: 'second', widget: 13, tab: 1 }),
  ])
  await screen.findByRole('textbox', { name: 'first' })
  expect(screen.getAllByRole('textbox').map((box) => box.getAttribute('aria-label'))).toEqual(['first', 'second', 'third'])
})

test('a failed fill puts the previous value back', async () => {
  apply.mockImplementation((async () => null) as never)
  await show([field({ value: { kind: 'text', text: 'kept' } })])
  const box = await screen.findByRole('textbox', { name: 'name' })
  await userEvent.clear(box)
  await userEvent.type(box, 'lost{Enter}')
  await waitFor(() => expect(box).toHaveValue('kept'))
})

test('nothing is sent while another fill is still running', async () => {
  let finish: (info: DocInfo) => void = () => {}
  apply.mockImplementation(() => new Promise<DocInfo>((resolve) => { finish = resolve }))
  await show([field({}), field({ name: 'second', widget: 12, field: 11 })])
  const [first, second] = await screen.findAllByRole('textbox')
  await userEvent.type(first, 'a{Enter}')
  await waitFor(() => expect(apply).toHaveBeenCalledTimes(1))
  expect(second).toBeDisabled()
  finish(doc)
})

test('text over 10 000 characters says how many to remove and is not sent', async () => {
  await show([field({})])
  const box = await screen.findByRole('textbox', { name: 'name' })
  fireEvent.change(box, { target: { value: 'a'.repeat(10_003) } })
  fireEvent.keyDown(box, { key: 'Enter' })
  expect(await screen.findByText(/Remove 3 characters/)).toBeInTheDocument()
  expect(setFieldValue).not.toHaveBeenCalled()
})

test('highlighting shades the widgets, and a non-interactive layer shows outlines only', async () => {
  const view = await show([field({})], { highlight: true })
  await screen.findByRole('textbox', { name: 'name' })
  expect(view.container.querySelector('.form-layer')).toHaveClass('form-highlight')
  cleanup()
  const outlines = await show([field({})], { highlight: true, interactive: false })
  await waitFor(() => expect(outlines.container.querySelectorAll('.form-widget')).toHaveLength(1))
  expect(screen.queryByRole('textbox')).toBeNull()
})

test('the controls stay mounted while the list is fetched again for a new revision', async () => {
  const view = await show([field({})])
  const box = await screen.findByRole('textbox', { name: 'name' })
  vi.mocked(listFormFields).mockReturnValue(new Promise(() => {}))
  view.rerender(<FormLayer doc={{ ...doc, revision: 5 }} page={0} scale={2} highlight={false} interactive applyEdit={apply as never} />)
  await waitFor(() => expect(listFormFields).toHaveBeenLastCalledWith(1, 0, 5))
  expect(screen.getByRole('textbox', { name: 'name' })).toBe(box)
})
