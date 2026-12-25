// A small, still picture of Still in a theme, for the theme window: the real screens' own classes with
// sample content, drawn at 1280 × 800 and scaled to fit. Nothing in it can be clicked or read out.
import { useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import {
  AlignLeft, ArrowDownToLine, ArrowUpFromLine, ChevronDown, ChevronRight, Code2, FileCode2, FilePlus2, FileText, Files, Folder, FolderOpen, FolderPlus,
  GitBranch, GitCommitHorizontal, Hammer, Keyboard, Maximize2, Minus, Moon, Package, Palette, Plus, RefreshCw, Search, Server, Settings2, Sparkles, Square, SquareTerminal, Sun, X, type LucideIcon,
} from 'lucide-react'
import { StillMark } from './Mark'
import { type Theme, themeVariables } from './themes'
import { Icon, LayoutIcon } from './ui'

export type Picture = 'code' | 'home' | 'git' | 'settings'
export const pictures: { id: Picture; label: string }[] = [
  { id: 'code', label: 'Code' }, { id: 'home', label: 'Home' }, { id: 'git', label: 'Source control' }, { id: 'settings', label: 'Settings' },
]

const WIDTH = 1280, HEIGHT = 800

export function ThemePicture({ theme, picture }: { theme: Theme; picture: Picture }) {
  const frame = useRef<HTMLDivElement>(null)
  const [scale, setScale] = useState(0)
  useLayoutEffect(() => {
    const node = frame.current
    if (!node) return
    const measure = () => setScale(node.clientWidth / WIDTH)
    measure()
    const watcher = new ResizeObserver(measure)
    watcher.observe(node)
    return () => watcher.disconnect()
  }, [])
  return <div ref={frame} className="theme-picture" aria-hidden="true" inert>
    <div className="theme-scope" data-theme={theme.kind} style={{ ...themeVariables(theme), '--editor-solid': 'var(--editor)', colorScheme: theme.kind, width: WIDTH, height: HEIGHT, transform: `scale(${scale})` } as CSSProperties}>
      {picture === 'home' ? <HomePicture dark={theme.kind === 'dark'} /> : <>
        <Workbench git={picture === 'git'} />
        {picture === 'settings' && <SettingsPicture />}
      </>}
    </div>
  </div>
}

const Button = ({ glyph, className = '' }: { glyph: LucideIcon; className?: string }) => <span className={'icon-btn ' + className}><Icon glyph={glyph} /></span>
const Controls = () => <div className="window-controls"><Button glyph={Minus} /><Button glyph={Square} /><Button glyph={X} /></div>
const Brand = () => <span className="brand"><StillMark /><span className="brand-word"><i>[</i>still<i>]</i></span></span>

/** Colours a line of Python the way the editor does. */
function paint(line: string): ReactNode[] {
  const parts = line.split(/(#.*|"""[^"]*"""|f?"[^"]*"|\b\d[\d_.]*\b|\b[A-Za-z_]\w*\b(?=\()|\b[A-Za-z_]\w*\b|[-+*/=<>.,()[\]@:]+)/)
  let before = ''
  return parts.map((text, index) => {
    const name = /^[A-Za-z_]/.test(text) && !/^f"/.test(text)
    const color = !text.trim() ? '' : text.startsWith('#') ? 'comment' : /^f?"/.test(text) ? 'string' : /^\d/.test(text) || /^(True|None)$/.test(text) ? 'number'
      : /^(from|import|class|def|return|for|in)$/.test(text) ? 'keyword' : before === 'class' || /^[A-Z][a-z]/.test(text) ? 'type' : name && parts[index + 1]?.startsWith('(') ? 'function'
        : name && before.endsWith('.') ? 'property' : name ? 'variable' : 'operator'
    if (text.trim()) before = text
    return <span key={index} style={color ? { color: `var(--${color})`, fontStyle: color === 'comment' ? 'var(--comment-style)' : undefined } : undefined}>{text}</span>
  })
}

const sample = `"""Calculate the orbital period of a body around Earth."""

from dataclasses import dataclass
from math import pi, sqrt

EARTH_RADIUS_KM = 6_371
EARTH_MU = 398_600.4418


@dataclass(frozen=True)
class Orbit:
    name: str
    altitude_km: float

    # minutes for one turn
    def period_minutes(self) -> float:
        radius = EARTH_RADIUS_KM + self.altitude_km
        return 2 * pi * sqrt(radius**3 / EARTH_MU) / 60


def main() -> None:
    orbits = [
        Orbit("ISS", 408),
        Orbit("Hubble", 540),
    ]

    for orbit in orbits:
        print(f"{orbit.name}: {orbit.period_minutes():.2f} min")`.split('\n')

const tree: [name: string, depth: number, glyph: LucideIcon, mark?: string][] = [
  ['src', 0, FolderOpen], ['app.py', 1, FileCode2, 'M'], ['Main.java', 1, FileCode2], ['tests', 0, FolderOpen], ['test_orbit.py', 1, FileCode2, 'U'], ['.gitignore', 0, FileText], ['README.md', 0, FileText], ['requirements.txt', 0, FileText],
]

function Workbench({ git }: { git: boolean }) {
  return <div className="app bench-app">
    <header className="chrome">
      <div className="chrome-left"><Brand /><span className="chrome-slash">/</span><span className="chrome-project">Orbit Lab</span></div>
      <div className="chrome-center" />
      <div className="chrome-actions">
        <div className="picture-toggles">{(['left', 'bottom', 'right', 'focus', 'overview'] as const).map(part => <LayoutIcon key={part} part={part} on={part === 'left'} />)}</div>
        <Button glyph={Settings2} /><span className="chrome-branch">main</span><span className="run">Run</span><Controls />
      </div>
    </header>
    <div className="bench" style={{ gridTemplateColumns: '260px minmax(0, 1fr) 0 0', gridTemplateRows: 'minmax(0, 1fr) 0' }}>
      <div className="slot slot-side is-open"><aside className="island side" style={{ width: 240 }}>
        <div className="picture-views">{([Files, Search, GitBranch, Package, Server] as const).map((glyph, index) => <span key={index} className={index === (git ? 2 : 0) ? 'is-active' : ''}><Icon glyph={glyph} size={14} /></span>)}</div>
        {git ? <div className="side-body">
          <div className="side-head"><h2 className="section-label">Source Control</h2><Button glyph={RefreshCw} /></div>
          <div className="sidebar-content">
            <span className="branch-button"><Icon glyph={GitBranch} size={13} /><span className="truncate">main</span><Icon glyph={ChevronDown} size={13} /></span>
            <span className="field-label">Commit message</span><span className="field picture-message">Show periods in minutes</span>
            <span className="text-btn primary mt-1 w-full"><Icon glyph={GitCommitHorizontal} size={13} />Commit</span>
            <div className="mt-2 grid grid-cols-2 gap-2"><span className="text-btn"><Icon glyph={ArrowDownToLine} size={13} />Pull</span><span className="text-btn"><Icon glyph={ArrowUpFromLine} size={13} />Push</span></div>
            <section className="panel-group"><h3>Changes<span>2</span></h3>
              {[['app.py', 'src', 'M'], ['test_orbit.py', 'tests', 'U']].map(([name, folder, code]) => <div key={name} className="panel-row"><span className="panel-row-main"><Icon glyph={FileCode2} size={13} /><span>{name}</span><span className="help">{folder}</span></span><span className={'status-code code-' + code}>{code}</span></div>)}
            </section>
          </div>
        </div> : <div className="side-body">
          <div className="side-head"><h2 className="section-label">Explorer</h2><div className="flex items-center gap-0.5"><Button glyph={FilePlus2} /><Button glyph={FolderPlus} /><Button glyph={RefreshCw} /></div></div>
          <div className="tree-scroll">
            <span className="project-row"><Icon glyph={ChevronDown} size={12} /><Icon glyph={Folder} size={14} /><span className="truncate">Orbit Lab</span></span>
            {tree.map(([name, depth, glyph, mark]) => <span key={name} className={'tree-row' + (name === 'app.py' ? ' is-active' : '')} style={{ paddingLeft: 11 + depth * 15, paddingRight: 9 }}>
              <span className="tree-chev">{glyph === FolderOpen && <Icon glyph={ChevronDown} size={12} />}</span><Icon glyph={glyph} size={14} className="file-muted" /><span className="tree-name">{name}</span>{mark && <span className={'tree-mark' + (mark === 'U' ? ' untracked' : '')}>{mark}</span>}
            </span>)}
          </div>
          <section className="symbols-panel"><span className="outline-head"><Icon glyph={ChevronRight} size={12} /><span className="section-label">Outline</span></span></section>
        </div>}
      </aside></div>
      <div className="island main">
        <div className="tab-strip">
          <div className="tab-scroll">{['README.md', 'app.py', 'Main.java'].map(name => <span key={name} className={'tab' + (name === 'app.py' ? ' is-active' : '')}><span className="tab-select">{name}</span></span>)}<Button glyph={Plus} className="tab-add" /></div>
          <div className="tab-tools"><span className="crumb-symbol">Orbit</span><Button glyph={Hammer} /></div><Button glyph={Maximize2} className="tab-max" />
        </div>
        <pre className="picture-code">{sample.map((line, index) => <span key={index} className={index === 10 ? 'is-current' : ''}><i>{index + 1}</i>{index === 5 ? <mark>{paint(line)}</mark> : paint(line)}</span>)}</pre>
      </div>
    </div>
    <footer className="status">
      <span className="status-item"><span>main<span className="status-amber"> · 2 changed</span></span></span><span className="status-item">0 errors · 0 warnings</span><div className="flex-1" />
      <span className="status-item">Ln 11, Col 1</span><span className="status-item">Spaces: 4</span><span className="status-item">Python</span><span className="status-item"><span className="status-dot" />Python 3.13 · .venv</span>
    </footer>
  </div>
}

const projects = [['Orbit Lab', 'Python, Java · 1h ago'], ['Weather Station', 'Python · yesterday'], ['Portfolio', 'HTML · 3 days ago'], ['Chess Clock', 'Java · last week'], ['Notes', 'Markdown · 2 weeks ago']]

function HomePicture({ dark }: { dark: boolean }) {
  return <div className="app home-app">
    <header className="chrome"><div className="chrome-left"><Brand /></div><div /><div className="chrome-actions"><Button glyph={dark ? Sun : Moon} /><span className="quiet-link">Settings</span><Controls /></div></header>
    <div className="home"><div className="paper">
      <header className="paper-hero"><h1>Good morning.</h1><p>Pick up where you left off, or start something new.</p>
        <div className="paper-actions"><span className="paper-btn primary picture-btn">New project</span>{['Open folder', 'Open file', 'Clone', 'Connect to server'].map(label => <span key={label} className="calm-action picture-btn">{label}</span>)}</div></header>
      <section className="home-projects">
        <div className="proj-head"><h2>Projects</h2><span className="proj-search" /><span className="calm-sort"><span>Recent</span><span className="muted">Name</span></span></div>
        <div className="proj-grid">{projects.map(([name, meta]) => <div key={name} className="proj-card calm-row"><span className="project-open"><span className="calm-name">{name}</span><span className="calm-meta">{meta}</span></span></div>)}</div>
      </section>
    </div></div>
  </div>
}

const sections: [string, LucideIcon][] = [['Appearance', Palette], ['Editor', Code2], ['Formatting', AlignLeft], ['Shortcuts', Keyboard], ['Git and GitHub', GitBranch], ['AI', Sparkles], ['Terminal', SquareTerminal]]

function SettingsPicture() {
  const row = (label: string, note: string, control: ReactNode) => <div className="setting-row"><span className="setting-text"><span>{label}</span><small>{note}</small></span>{control}</div>
  const toggle = (on: boolean) => <span className={'switch' + (on ? ' on' : '')}><span /></span>
  return <div className="picture-settings"><div className="settings">
    <div className="settings-nav"><span className="settings-search"><Icon glyph={Search} size={13} />Search settings</span>
      {sections.map(([label, glyph], index) => <span key={label} className={'picture-nav' + (index === 1 ? ' is-active' : '')}><Icon glyph={glyph} size={14} />{label}</span>)}</div>
    <div className="settings-body"><header className="settings-head"><h2>Editor</h2><Button glyph={X} /></header>
      <div className="settings-scroll">
        <section className="settings-group"><h3>Cursor</h3>
          {row('Shape', 'The text cursor in the editor', <span className="segmented">{['Line', 'Block', 'Underline'].map((label, index) => <span key={label} className={'picture-choice' + (index ? '' : ' is-active')}>{label}</span>)}</span>)}
          {row('Blink', 'Fade the cursor in and out while you’re not typing', toggle(true))}
          {row('Smooth movement', 'Glide between places instead of jumping', toggle(false))}</section>
        <section className="settings-group"><h3>Saving</h3>
          {row('Format on save', 'Uses the project’s own formatter when it has one', toggle(true))}
          {row('Trim spaces at line ends', 'Whenever a file is saved', toggle(false))}
          <span className="text-btn">Reset these settings</span> <span className="text-btn primary">Done</span></section>
      </div></div>
  </div></div>
}
