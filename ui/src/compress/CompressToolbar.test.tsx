import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { CompressSummary } from './CompressSummary'
import { CompressToolbar } from './CompressToolbar'
import { preview, source } from './fixtures.test-helper'
import { useCompress } from './useCompress'

afterEach(cleanup)

function fixtureState(overrides: Partial<ReturnType<typeof useCompress>> = {}) {
  return {
    mode: 'percent' as const, percent: 50, mb: 5,
    smallerCopy: false, canTrySmallerCopy: false,
    trySmallerCopy: vi.fn(), useNormalCompression: vi.fn(),
    setMode: vi.fn(), setPercent: vi.fn(), setMb: vi.fn(),
    running: false, stale: false, progress: null, result: preview, error: null, cancel: vi.fn(),
    ...overrides,
  }
}

test('no gain disables save', () => {
  const result = { ...preview, targetMet: false, report: { ...preview.report, bytesAfter: preview.report.bytesBefore } }
  render(<>
    <CompressToolbar state={fixtureState({ result })} canSave onSave={vi.fn()} />
    <CompressSummary result={result} progress={null} running={false} stale={false} />
  </>)
  expect(screen.getByText("This file can't be made smaller.")).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Save compressed copy…' })).toBeDisabled()
})

test('saving requires a current result and permission from the app', () => {
  const onSave = vi.fn()
  const { rerender } = render(<CompressToolbar state={fixtureState()} canSave onSave={onSave} />)
  const save = screen.getByRole('button', { name: 'Save compressed copy…' })
  fireEvent.click(save)
  expect(onSave).toHaveBeenCalledOnce()
  rerender(<CompressToolbar state={fixtureState({ stale: true })} canSave onSave={onSave} />)
  expect(save).toBeDisabled()
  rerender(<CompressToolbar state={fixtureState()} canSave={false} onSave={onSave} />)
  expect(save).toBeDisabled()
})

test('Cancel is actionable only while a preview is running', () => {
  const cancel = vi.fn()
  const { rerender } = render(<CompressToolbar state={fixtureState({ running: true, cancel })} canSave onSave={vi.fn()} />)
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(cancel).toHaveBeenCalledOnce()
  expect(screen.getByRole('button', { name: 'Save compressed copy…' })).toBeDisabled()
  rerender(<CompressToolbar state={fixtureState()} canSave onSave={vi.fn()} />)
  expect(screen.queryByRole('button', { name: 'Cancel' })).toBeNull()
})

test('max-size mode keeps the custom input visible at preset values', () => {
  function Harness() {
    const state = useCompress({ doc: source, active: false })
    return <CompressToolbar state={state} canSave={false} onSave={vi.fn()} />
  }
  render(<Harness />)
  const toolbar = within(screen.getByRole('toolbar', { name: 'Compress' }))
  fireEvent.click(toolbar.getByRole('radio', { name: 'No bigger than' }))
  const preset = toolbar.getByRole('combobox', { name: 'Maximum size' })
  expect(preset).toHaveValue('5')
  fireEvent.change(preset, { target: { value: 'custom' } })
  const input = toolbar.getByRole('spinbutton', { name: 'Custom maximum size (MB)' })
  fireEvent.change(input, { target: { value: '10' } })
  expect(preset).toHaveValue('custom')
  expect(input).toHaveValue(10)
})
