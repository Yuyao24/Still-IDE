// The introduction's pictures: Still's icon beside the greeting, its two squares moving one place with each
// setup step, and the same icon large and faint behind it (one for the welcome page, one for the setup). The
// large ones never move. Everything is in the units of the app icon (src-tauri/icons/icon-source.svg); the
// tones, sizes and the opening are in styles.css.
import { useEffect, useId, useState } from 'react'

type Point = [x: number, y: number]
// Where each square is, in order. Walked one place at a time, so a square follows its line and never cuts
// across the middle. The one place that isn't a step is the corner the grey square goes back through.
const PLACES: { bright: Point; grey: Point }[] = [
  { bright: [33.9, 14.1], grey: [7.8, 29.4] },
  { bright: [33.9, 33.9], grey: [7.8, 18.6] },
  { bright: [14.1, 33.9], grey: [7.8, 7.8] },
  { bright: [14.1, 14.1], grey: [29.4, 7.8] },
  { bright: [24, 14.1], grey: [7.8, 7.8] },
  { bright: [33.9, 14.1], grey: [7.8, 29.4] },
]
const PLACE_OF_STEP = [0, 1, 2, 3, 5]
const WALK = 1250

const FAINT = 'M1.8 1.8H42.2V42.2H1.8V35H3.8V40.2H40.2V3.8H3.8V26H1.8Z' // the outer line
  + 'M29.76 12.93H12.93V35.07H35.07V18.24H32.73V32.73H15.27V15.27H29.76Z' // the inner line
  + 'M18.42 18.42H29.58V29.58H18.42ZM21.48 21.48V26.52H26.52V21.48Z' // the centre
  + 'M5.55 27.15H10.05V31.65H5.55ZM31.2 11.4H36.6V16.8H31.2Z' // the two squares

/** A rectangle that slides when its numbers change (they are CSS properties, so they can be transitions). */
function Slide({ x, y, width, height, className }: { x: number; y: number; width: number; height: number; className?: string }) {
  return <rect className={className} style={{ x: x + 'px', y: y + 'px', width: width + 'px', height: height + 'px' } as React.CSSProperties} />
}
const square = ([x, y]: Point, size: number) => ({ x: x - size / 2, y: y - size / 2, width: size, height: size })
/** The opening in the outer line around the grey square: on past the line on the sides that it touches. */
const opening = ([x, y]: Point) => {
  const left = x - (x < 10 ? 7 : 4.5), top = y - (y < 10 ? 7 : 4.5)
  return { x: left, y: top, width: x + 4.5 - left, height: y + 4.5 - top }
}

export default function IntroMark({ step }: { step: number }) {
  const id = useId()
  const goal = PLACE_OF_STEP[step]
  const [place, setPlace] = useState(goal)
  const [pace, setPace] = useState(WALK)
  const [aim, setAim] = useState(goal)
  if (aim !== goal) {
    setAim(goal)
    const still = document.documentElement.classList.contains('reduce-motion')
    setPace(WALK / Math.max(1, Math.abs(goal - place)))
    setPlace(still ? goal : place + Math.sign(goal - place))
  }
  useEffect(() => {
    if (place === goal) return
    const timer = setTimeout(() => setPlace(place + Math.sign(goal - place)), pace)
    return () => clearTimeout(timer)
  }, [place, goal, pace])
  const { bright, grey } = PLACES[place]

  return <>
    <svg className="intro-large is-welcome" viewBox="1.8 1.8 40.4 40.4" aria-hidden="true"><path d={FAINT} /></svg>
    {/* From the window's left edge to the strong square's right edge, and from that square's top down. The rest of
        the outer line shows above it (overflow is visible, in styles.css), and is cut off on the right. */}
    <svg className="intro-large is-setup" viewBox="1.8 11.4 34.8 30.8" preserveAspectRatio="xMaxYMin meet" aria-hidden="true"><path d={FAINT} /></svg>
    <svg className="intro-mark" viewBox="1.8 1.8 40.4 40.4" aria-hidden="true" style={{ '--pace': pace + 'ms' } as React.CSSProperties}>
      <mask id={id + 'o'} maskUnits="userSpaceOnUse" x="0" y="0" width="48" height="48"><rect width="48" height="48" fill="#fff" /><Slide {...opening(grey)} /></mask>
      <mask id={id + 'i'} maskUnits="userSpaceOnUse" x="0" y="0" width="48" height="48"><rect width="48" height="48" fill="#fff" /><Slide {...square(bright, 8.28)} /></mask>
      <g className="intro-mark-soft">
        <rect className="is-outer" x="2.8" y="2.8" width="38.4" height="38.4" fill="none" stroke="currentColor" strokeWidth="2" mask={`url(#${id}o)`} />
        <rect className="is-middle" x="14.1" y="14.1" width="19.8" height="19.8" fill="none" stroke="currentColor" strokeWidth="2.34" mask={`url(#${id}i)`} />
        <Slide className="is-outer" {...square(grey, 4.5)} />
      </g>
      <rect className="is-centre" x="19.95" y="19.95" width="8.1" height="8.1" fill="none" stroke="currentColor" strokeWidth="3.06" />
      <Slide className="is-middle" {...square(bright, 5.4)} />
    </svg>
  </>
}
