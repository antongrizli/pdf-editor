import { useEffect, useState } from 'react'
import { installScanModel, ocrAvailability, removeScanModel, scanModelEnabled, scanModelInstalled, setScanModelEnabled } from '../api/ipc'
import type { ScanModelProgress } from '../api/ipc'
import { describeError, isCoreError } from '../errors'

function Info({ label, children }: { label: string; children: string }) {
  return <details className="settings-info">
    <summary aria-label={label}>ⓘ</summary>
    <p>{children}</p>
  </details>
}

export default function SettingsView() {
  const [installed, setInstalled] = useState<boolean>()
  const [enabled, setEnabled] = useState(false)
  const [progress, setProgress] = useState<ScanModelProgress>()
  const [operation, setOperation] = useState<'install' | 'remove' | 'toggle'>()
  const [error, setError] = useState<string>()
  const [unavailable, setUnavailable] = useState<string>()

  useEffect(() => {
    let current = true
    void Promise.resolve().then(() => ocrAvailability()).then((availability) => {
      if (current && availability && !availability.available) {
        setUnavailable(availability.detail ?? 'Apple Vision text recognition is unavailable on this Mac.')
      }
    }).catch(() => {})
    return () => { current = false }
  }, [])

  useEffect(() => {
    let current = true
    void Promise.all([scanModelInstalled(), scanModelEnabled()]).then(([installed, enabled]) => {
      if (current) {
        setInstalled(installed)
        setEnabled(enabled)
      }
    }).catch(() => {
      if (current) setError('Could not check whether LaMa is installed.')
    })
    return () => { current = false }
  }, [])

  async function updateModel(next: 'install' | 'remove') {
    setOperation(next)
    setError(undefined)
    try {
      if (next === 'install') {
        setProgress(undefined)
        await installScanModel(setProgress)
      } else {
        await removeScanModel()
      }
      setInstalled(next === 'install')
      setEnabled(next === 'install' && await scanModelEnabled())
    } catch (error) {
      setError(isCoreError(error) ? describeError(error) : 'The model could not be updated.')
    } finally {
      setOperation(undefined)
    }
  }

  async function toggleModel(next: boolean) {
    setOperation('toggle')
    setError(undefined)
    try {
      await setScanModelEnabled(next)
      setEnabled(next)
    } catch (error) {
      setError(isCoreError(error) ? describeError(error) : 'The setting could not be saved.')
    } finally {
      setOperation(undefined)
    }
  }

  const download = operation === 'install' && progress?.stage === 'downloading' ? progress : undefined

  return (
    <section className="settings-view" aria-labelledby="scanned-text-settings">
      <h2 id="scanned-text-settings">Scanned Text</h2>
      <p>Apple Vision recognizes text and makes scanned PDFs searchable.</p>
      {unavailable && <p role="status">{unavailable}</p>}
      <section className="settings-section" aria-labelledby="background-settings">
        <h3 id="background-settings">Background Reconstruction</h3>
        <p>Install LaMa to edit recognized text over uneven or patterned backgrounds. Reconstruction runs on this Mac.</p>
        <div className="settings-model">
          <div>
            <div className="settings-label">
              <strong>LaMa</strong>
              <Info label="About LaMa">LaMa uses about 207 MiB of additional disk space. Reconstructing backgrounds uses extra CPU or GPU time and can make edits take longer.</Info>
            </div>
            <span role="status">{operation === 'install' ? progress?.stage === 'preparing' ? 'Preparing LaMa on this Mac…'
              : download ? `Downloading LaMa · ${Math.floor(download.received / 1048576)} of ${Math.ceil(download.total / 1048576)} MiB`
              : 'Starting LaMa download…'
              : operation === 'remove' ? 'Removing LaMa…'
              : installed === undefined ? 'Checking installation…'
              : installed ? 'Installed · about 207 MiB' : 'Optional download · about 207 MiB'}</span>
          </div>
          {installed !== undefined && (
            <button type="button" disabled={operation !== undefined}
              onClick={() => void updateModel(installed ? 'remove' : 'install')}>
              {installed ? 'Remove Model' : 'Install Model'}
            </button>
          )}
        </div>
        {download && <progress aria-label="LaMa download progress" value={download.received} max={download.total} />}
        <div className="settings-label settings-toggle">
          <label><input type="checkbox" role="switch" checked={enabled} disabled={!installed || !!operation}
            onChange={(event) => void toggleModel(event.currentTarget.checked)} /> Use LaMa on uneven backgrounds</label>
          <Info label="About automatic background reconstruction">With this enabled, the editor uses LaMa when a solid paper fill is unsuitable. The reconstructed pattern is an estimate. With it off, those lines stay read-only. Apple Vision still recognizes text.</Info>
        </div>
        {error && <p role="alert">{error}</p>}
      </section>
    </section>
  )
}
