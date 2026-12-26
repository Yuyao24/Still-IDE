// Small movements for icons, each played once when its button is clicked. (The ones that show a state, like
// the sidebar's filled part or the sun and moon, are transitions in styles.css.) “Reduce motion” turns them off.
import { Maximize2, Minimize2, Plus, RefreshCw, Settings2, Trash2, type LucideIcon } from 'lucide-react'

/** Which part of the icon moves (a selector inside its svg; '' is the whole icon), and how. */
type Move = [part: string, frames: Keyframe[], duration: number]

const there = (transform: string): Keyframe[] => [{ transform: 'none' }, { transform, offset: .45 }, { transform: 'none' }]

const arrows = (sign: 1 | -1): Move[] => [
  // Each arrow is a head and a line: the upper right one, then the lower left one.
  [':nth-child(1), :nth-child(3)', there(`translate(${3 * sign}px, ${-3 * sign}px)`), 340],
  [':nth-child(2), :nth-child(4)', there(`translate(${-3 * sign}px, ${3 * sign}px)`), 340],
]
// In the icon for restoring, the first head and the first line belong to different arrows.
const inward = (sign: 1 | -1): Move[] => [
  [':nth-child(2), :nth-child(3)', there(`translate(${3 * sign}px, ${-3 * sign}px)`), 340],
  [':nth-child(1), :nth-child(4)', there(`translate(${-3 * sign}px, ${3 * sign}px)`), 340],
]

const clicked = new Map<LucideIcon, Move[]>([
  [RefreshCw, [['', [{ transform: 'none' }, { transform: 'rotate(360deg)' }], 520]]],
  [Plus, [['', [{ transform: 'none' }, { transform: 'rotate(90deg)' }], 320]]],
  // The lid lifts at its left end.
  [Trash2, [[':nth-child(1), :nth-child(3)', there('translateY(-2px) rotate(-14deg)').map(frame => ({ ...frame, transformOrigin: '3px 6px' })), 380]]],
  // The two handles slide past each other and back, each line giving way to its handle.
  [Settings2, [
    [':nth-child(4)', there('translateX(10px)'), 460], [':nth-child(1)', there('translateX(-7px)'), 460],
    [':nth-child(3)', there('translateX(-10px)'), 460], [':nth-child(2)', there('translateX(5px)'), 460],
  ]],
])

/** Whether movement is turned off, in Still’s settings or the system’s. */
export const motionReduced = () => document.documentElement.classList.contains('reduce-motion') || Boolean(window.matchMedia?.('(prefers-reduced-motion: reduce)').matches)

function play(button: Element | null, moves: Move[]) {
  const svg = button?.querySelector('svg')
  if (!svg?.animate || motionReduced()) return
  for (const [part, frames, duration] of moves) {
    const targets = part ? svg.querySelectorAll(part.split(', ').map(item => ':scope > ' + item).join(', ')) : [svg]
    targets.forEach(target => target.animate(frames, { duration, easing: 'cubic-bezier(.65, 0, .25, 1)' }))
  }
}

export function playClick(button: Element, glyph: LucideIcon) {
  const moves = clicked.get(glyph)
  if (moves) play(button, moves)
}

/** The arrows push out as something grows to fill the window, and pull in as it goes back. */
export function playMaximize(button: Element | null, maximized: boolean) {
  play(button, maximized ? inward(1) : arrows(-1))
}
export const maximizeGlyph = (maximized: boolean) => maximized ? Minimize2 : Maximize2

/** The bell swings once from its top when something arrives, its clapper sliding a little behind it. */
export function playBell(button: Element | null) {
  const origin = { transformOrigin: '7px 2px' }
  play(button, [
    ['g', [{ transform: 'none', ...origin }, { transform: 'rotate(14deg)', offset: .22, ...origin }, { transform: 'rotate(-11deg)', offset: .48, ...origin }, { transform: 'rotate(6deg)', offset: .74, ...origin }, { transform: 'none', ...origin }], 830],
    ['path', [{ transform: 'none' }, { transform: 'translateX(-1.75px)', offset: .25 }, { transform: 'translateX(1.75px)', offset: .5 }, { transform: 'translateX(-.6px)', offset: .75 }, { transform: 'none' }], 860],
  ])
}
