// Moving settings between computers: one JSON file with every setting, theme, snippet and shortcut
// (never API keys or tokens, which live in the system's credential store).
import { open, save } from '@tauri-apps/plugin-dialog'
import { launcher } from './bridge'
import { type Settings, defaults, merge } from './settings'
import { usable } from './settingsCheck'

export async function exportSettingsFile(settings: Settings): Promise<boolean> {
  const path = await save({ title: 'Export settings', defaultPath: 'still-settings.json', filters: [{ name: 'Still settings', extensions: ['json'] }] })
  if (!path) return false
  await launcher.writeText(path, JSON.stringify({ still: 'settings', version: 1, settings }, null, 2))
  return true
}

/** Asks for a settings export and applies it. Returns what to tell the person, or null if cancelled. */
export async function importSettingsFile(update: (change: Partial<Settings>) => void): Promise<string | null> {
  const path = await open({ title: 'Import settings', multiple: false, directory: false, filters: [{ name: 'Still settings', extensions: ['json'] }] })
  if (typeof path !== 'string') return null
  const parsed = JSON.parse(await launcher.readText(path)) as { still?: string; settings?: Record<string, unknown> }
  const incoming = parsed?.still === 'settings' && parsed.settings && typeof parsed.settings === 'object' ? parsed.settings : null
  if (!incoming) throw new Error("That file isn't a Still settings export.")
  const { change, refused } = importable(incoming)
  update(change)
  return 'Imported ' + Object.keys(change).length + ' settings.' + (refused === 1 ? ' One had a value Still can’t use and stayed as it was.' : refused ? ' ' + refused + ' had values Still can’t use and stayed as they were.' : '')
}

/** The part of an export that can be used: known settings with values Still can work with. */
export function importable(incoming: Record<string, unknown>): { change: Partial<Settings>; refused: number } {
  const known = Object.keys(incoming).filter((key): key is keyof Settings => key !== 'introSeen' && Object.hasOwn(defaults, key))
  const good = known.filter(key => usable(key, incoming[key], defaults))
  // Lists come through without the entries that can't be used.
  const cleaned = merge({ ...defaults, ...Object.fromEntries(good.map(key => [key, incoming[key]])) })
  return { change: Object.fromEntries(good.map(key => [key, cleaned[key]])), refused: known.length - good.length }
}
