import { useEffect, useRef, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { Minus, Square, X } from 'lucide-react'
import { desktop } from './bridge'
import { IconButton } from './ui'

/** The slim 36px window chrome. Empty areas drag the window; double-click maximizes. */
export function TitleBar({ left, center, right, onError, onClose, autoHide }: {
  left: ReactNode; center?: ReactNode; right?: ReactNode; onError: (error: unknown) => void; onClose?: () => void; autoHide?: boolean
}) {
  // Windows 11 shows its Snap layouts over a maximise button the mouse rests on, but knows only buttons it
  // draws itself. Rust asks for them (and does nothing on other systems).
  const resting = useRef<ReturnType<typeof setTimeout>>(undefined)
  const rest = () => { clearTimeout(resting.current); if (navigator.platform.startsWith('Win')) resting.current = setTimeout(() => { void invoke('show_snap_layouts').catch(() => {}) }, 600) }
  const leave = () => clearTimeout(resting.current)
  useEffect(() => leave, [])
  const bar = <header className="chrome" onMouseDown={event => {
    if (desktop && event.button === 0 && !(event.target as Element).closest('button, input, a, [role="menu"]')) {
      const current = getCurrentWindow()
      void (event.detail === 2 ? current.toggleMaximize() : current.startDragging()).catch(onError)
    }
  }}>
    <div className="chrome-left">{left}</div>
    <div className="chrome-center">{center}</div>
    <div className="chrome-actions">
      {right}
      {desktop && <div className="window-controls">
        <IconButton glyph={Minus} size={13} label="Minimize" onClick={() => { void getCurrentWindow().minimize().catch(onError) }} />
        <IconButton glyph={Square} size={11} label="Toggle maximize" onPointerEnter={rest} onPointerLeave={leave} onPointerDown={leave} onClick={() => { void getCurrentWindow().toggleMaximize().catch(onError) }} />
        <IconButton glyph={X} size={14} label="Close window" className="window-close" onClick={() => { if (onClose) onClose(); else void getCurrentWindow().close().catch(onError) }} />
      </div>}
    </div>
  </header>
  // Hidden until the pointer reaches the top edge of the window (Settings → Appearance).
  return autoHide ? <div className="chrome-zone">{bar}</div> : bar
}
