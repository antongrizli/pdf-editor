import { takeStartupPath } from './ipc'

// Rust hands a window's startup path out only once, but React StrictMode mounts App twice in
// development: one request per page load is shared by every mount.
let startup: Promise<string | null> | null = null

export function takeStartupPathOnce(): Promise<string | null> {
  startup ??= takeStartupPath()
  return startup
}

export function resetStartupForTests(): void {
  startup = null
}
