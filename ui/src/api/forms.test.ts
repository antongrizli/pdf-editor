import { invoke } from '@tauri-apps/api/core'
import { beforeEach, expect, test, vi } from 'vitest'
import { getFormInfo, listFormFields, setFieldValue } from './ipc'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

beforeEach(() => vi.mocked(invoke).mockReset())

test('the form commands send the document, page and revision under their names', async () => {
  vi.mocked(invoke).mockResolvedValue({ fields: 2 })
  await getFormInfo(3)
  expect(invoke).toHaveBeenLastCalledWith('form_info', { doc: 3 })
  vi.mocked(invoke).mockResolvedValue([])
  await listFormFields(3, 1, 7)
  expect(invoke).toHaveBeenLastCalledWith('list_form_fields', { doc: 3, page: 1, revision: 7 })
  vi.mocked(invoke).mockResolvedValue({ id: 3 })
  await setFieldValue(3, 1, 7, { field: 12, value: { kind: 'checked', on: true } })
  expect(invoke).toHaveBeenLastCalledWith('set_field_value', {
    doc: 3, page: 1, revision: 7, patch: { field: 12, value: { kind: 'checked', on: true } },
  })
})

test('text over 10 000 characters is refused before invoking', async () => {
  await expect(setFieldValue(3, 0, 0, { field: 1, value: { kind: 'text', text: 'x'.repeat(10_001) } }))
    .rejects.toMatchObject({ kind: 'InvalidRequest' })
  await expect(setFieldValue(3, 0, 0, { field: 1, value: { kind: 'choice', values: ['y'.repeat(10_001)] } }))
    .rejects.toMatchObject({ kind: 'InvalidRequest' })
  expect(invoke).not.toHaveBeenCalled()
})
