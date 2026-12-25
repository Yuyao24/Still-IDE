// Making a custom theme, in a window of its own: a name, the theme to start from and its colours on the left,
// pictures of Still in those colours on the right. Nothing in Still changes until it's saved.
import { useEffect, useState } from 'react'
import { RotateCcw } from 'lucide-react'
import { changedColors, compose, fallbackFor, removeTheme, saveTheme, uniqueName, type Edits } from './customTheme'
import { useSettings } from './settings'
import { type Theme, editableColors, isHex, presets, resolve } from './themes'
import { ThemePicture, pictures, type Picture } from './ThemePicture'
import { Icon, Modal, Toggle } from './ui'

export function ThemeWindow({ edit, onClose }: { edit?: Theme; onClose: () => void }) {
  const { settings, theme: current, update } = useSettings()
  const { customThemes } = settings
  const choices = [...presets, ...customThemes.filter(item => item.id !== edit?.id)]
  // `origin` is what the edits are applied to: the saved theme while editing one, otherwise the theme it's based on.
  const [draft, setDraft] = useState<{ base?: Theme; origin: Theme; edits: Edits }>(() => {
    if (!edit) return { base: current, origin: current, edits: {} }
    return { base: choices.find(item => item.id === edit.basedOn), origin: edit, edits: {} }
  })
  const [name, setName] = useState(() => edit?.name ?? uniqueName('My theme', customThemes))
  const [italic, setItalic] = useState((edit ?? current).italicComments !== false)
  const [picture, setPicture] = useState<Picture>('code')
  const { base, origin, edits } = draft
  const theme = { ...compose(origin, edits), italicComments: italic }
  const { colors } = resolve(theme)
  const from = base ?? origin
  const fromColors = resolve(from).colors
  const changed = changedColors(theme, from)

  const setColors = (change: Edits) => setDraft(previous => ({ ...previous, edits: { ...previous.edits, ...change } }))
  /** Starts from another theme, keeping the colours already changed. */
  const setBase = (id: string) => {
    const next = choices.find(item => item.id === id)
    if (!next) return
    setDraft({ base: next, origin: next, edits: Object.fromEntries(changed.map(key => [key, colors[key]])) })
    if (italic === (from.italicComments !== false)) setItalic(next.italicComments !== false)
  }
  const save = () => {
    update(saveTheme(settings, {
      ...theme, id: edit?.id ?? 'custom-' + Date.now().toString(36), custom: true, basedOn: base?.id ?? edit?.basedOn,
      name: uniqueName(name.trim().slice(0, 60) || 'My theme', customThemes, edit?.id),
    }, current.id))
    onClose()
  }

  return <Modal title={edit ? 'Edit ' + edit.name : 'New custom theme'} onClose={onClose} className="theme-window" centered holds>
    <form className="theme-form" onSubmit={event => { event.preventDefault(); save() }} id="theme-form">
      <label>Name<input className="field" value={name} maxLength={60} onChange={event => setName(event.target.value)} spellCheck={false} autoFocus onFocus={event => { if (!edit) event.target.select() }} /></label>
      <label>Based on<span className="theme-base"><select className="field" value={base?.id ?? ''} onChange={event => setBase(event.target.value)}>
        {!base && <option value="" disabled>Its own colours</option>}
        {(['light', 'dark'] as const).map(kind => <optgroup key={kind} label={kind === 'light' ? 'Light' : 'Dark'}>
          {presets.filter(item => item.kind === kind).map(item => <option key={item.id} value={item.id}>{item.name}</option>)}</optgroup>)}
        {choices.length > presets.length && <optgroup label="Yours">{choices.slice(presets.length).map(item => <option key={item.id} value={item.id}>{item.name}</option>)}</optgroup>}
      </select><em>{theme.kind === 'dark' ? 'Dark' : 'Light'}</em></span></label>
      {(['Interface', 'Syntax', 'Status'] as const).map(group => <div key={group}>
        <p className="settings-caption">{group}</p>
        {editableColors.filter(item => item.group === group).map(({ key, label }) => <ColorField key={key} label={label} value={colors[key]}
          onChange={value => setColors({ [key]: value })} base={changed.includes(key) ? { name: from.name, reset: () => setColors({ [key]: fromColors[key] }) } : undefined} />)}
      </div>)}
      <Toggle label="Italic comments" checked={italic} onChange={setItalic} />
    </form>
    <div className="theme-stage">
      <ThemePicture theme={theme} picture={picture} />
      <div className="theme-thumbs" role="group" aria-label="Preview">
        {pictures.map(item => <div key={item.id} className={'theme-thumb' + (item.id === picture ? ' is-active' : '')}>
          <ThemePicture theme={theme} picture={item.id} />
          <button type="button" aria-pressed={item.id === picture} onClick={() => setPicture(item.id)}>{item.label}</button>
        </div>)}
      </div>
    </div>
    <footer className="theme-foot">
      <p>{changed.length ? <>{changed.length} {changed.length === 1 ? 'colour' : 'colours'} changed. <button type="button" className="link-btn" onClick={() => setDraft({ base, origin: from, edits: {} })}>Reset all</button></> : 'No colours changed yet.'}</p>
      <button type="button" className="text-btn" onClick={onClose}>Cancel</button>
      <button type="submit" form="theme-form" className="text-btn primary">Save theme</button>
    </footer>
  </Modal>
}

export function DeleteTheme({ theme, onClose }: { theme: Theme; onClose: () => void }) {
  const { settings, theme: current, update } = useSettings()
  const back = fallbackFor(theme, settings.customThemes)
  return <Modal title={'Delete ' + theme.name + '?'} onClose={onClose} centered>
    <div className="sheet-body">
      <p className="sheet-text">This can’t be undone.{current.id === theme.id && ' Still goes back to ' + back.name + (back.id === theme.basedOn ? ', the theme it was based on.' : '.')}</p>
      <div className="sheet-actions">
        <button className="text-btn" onClick={onClose}>Cancel</button>
        <button className="text-btn danger primary" onClick={() => { update(removeTheme(settings, theme)); onClose() }}>Delete theme</button>
      </div>
    </div>
  </Modal>
}

function ColorField({ label, value, onChange, base }: { label: string; value: string; onChange: (value: string) => void; base?: { name: string; reset: () => void } }) {
  const [text, setText] = useState(value)
  useEffect(() => setText(value), [value])
  const hex6 = value.length < 6 ? '#' + value.slice(1, 4).split('').map(char => char + char).join('') : value.slice(0, 7)
  return <div className={'color-field' + (base ? ' is-changed' : '')}>
    <label><input type="color" value={hex6} onChange={event => onChange(event.target.value)} /><span className="truncate">{label}</span></label>
    {base && <button type="button" className="color-reset" onClick={base.reset} title={'Back to ' + base.name} aria-label={'Reset ' + label}><Icon glyph={RotateCcw} size={11} /></button>}
    <input className="color-hex" value={text} spellCheck={false} aria-label={label + ' hex value'}
      onChange={event => { setText(event.target.value); if (isHex(event.target.value)) onChange(event.target.value.trim().toLowerCase()) }}
      onBlur={() => setText(value)} />
  </div>
}
