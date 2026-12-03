import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import AnnotationTextEditor from './AnnotationTextEditor'

afterEach(cleanup)

function setup(props: Partial<Parameters<typeof AnnotationTextEditor>[0]> = {}) {
  const onSave = vi.fn()
  const onCancel = vi.fn()
  render(<AnnotationTextEditor label="Note text" initial="" onSave={onSave} onCancel={onCancel} {...props} />)
  return { onSave, onCancel, box: screen.getByRole('textbox', { name: 'Note text' }) }
}

test('Save and ⌘Enter save what was typed, Cyrillic included; Esc cancels', async () => {
  const { onSave, onCancel, box } = setup()
  await userEvent.type(box, 'Привет')
  await userEvent.click(screen.getByRole('button', { name: 'Save' }))
  expect(onSave).toHaveBeenCalledWith('Привет')
  fireEvent.keyDown(box, { key: 'Enter', metaKey: true })
  expect(onSave).toHaveBeenCalledTimes(2)
  fireEvent.keyDown(box, { key: 'Escape' })
  expect(onCancel).toHaveBeenCalledTimes(1)
})

test('an empty note is allowed but empty free text is not', async () => {
  const note = setup({ allowEmpty: true })
  expect(screen.getByRole('button', { name: 'Save' })).toBeEnabled()
  await userEvent.click(screen.getByRole('button', { name: 'Save' }))
  expect(note.onSave).toHaveBeenCalledWith('')
  cleanup()
  const free = setup({ allowEmpty: false })
  expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled()
  await userEvent.type(free.box, '   ')
  expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled()
  fireEvent.keyDown(free.box, { key: 'Enter', metaKey: true })
  expect(free.onSave).not.toHaveBeenCalled()
  await userEvent.type(free.box, 'x')
  expect(screen.getByRole('button', { name: 'Save' })).toBeEnabled()
})

test('text over 10 000 characters disables Save and says how many to remove', () => {
  const { box, onSave } = setup()
  fireEvent.change(box, { target: { value: 'a'.repeat(10_003) } })
  expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled()
  expect(screen.getByText(/Remove 3 characters/)).toBeInTheDocument()
  fireEvent.keyDown(box, { key: 'Enter', ctrlKey: true })
  expect(onSave).not.toHaveBeenCalled()
})
