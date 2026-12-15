// Moving settings between computers: one JSON file with every setting, theme, snippet and shortcut
// (never API keys or tokens, which live in the system's credential store).
import { open, save } from '@tauri-apps/plugin-dialog'
import { launcher } from './bridge'
import type { Settings } from './settings'

export async function exportSettingsFile(settings: Settings): Promise<boolean> {
  const path = await save({ title: 'Export settings', defaultPath: 'still-settings.json', filters: [{ name: 'Still settings', extensions: ['json'] }] })
  if (!path) return false
  await launcher.writeText(path, JSON.stringify({ still: 'settings', version: 1, settings }, null, 2))
  return true
}

/** Asks for a settings export and applies it. Returns how many settings changed, or null if cancelled. */
export async function importSettingsFile(settings: Settings, update: (change: Partial<Settings>) => void): Promise<number | null> {
  const path = await open({ title: 'Import settings', multiple: false, directory: false, filters: [{ name: 'Still settings', extensions: ['json'] }] })
  if (typeof path !== 'string') return null
  const parsed = JSON.parse(await launcher.readText(path)) as { still?: string; settings?: Record<string, unknown> }
  const incoming = parsed?.still === 'settings' && parsed.settings && typeof parsed.settings === 'object' ? parsed.settings : null
  if (!incoming) throw new Error("That file isn't a Still settings export.")
  // Only known settings with the same kind of value; anything else in the file is ignored.
  const known = settings as unknown as Record<string, unknown>
  const change = Object.fromEntries(Object.entries(incoming).filter(([key, value]) => key !== 'introSeen' && key in known && typeof value === typeof known[key] && Array.isArray(value) === Array.isArray(known[key])))
  update(change as Partial<Settings>)
  return Object.keys(change).length
}
