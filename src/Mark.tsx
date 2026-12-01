import { useId } from 'react'

/** Still's mark: a hollow square planet inside a square orbit, framed by an outer orbit that is the mark's
 *  own edge. The small planets ride the orbits in gaps cut from their lines. Drawn in the theme's colours. */
export function StillMark({ size = 20 }: { size?: number }) {
  const cut = useId().replace(/:/g, '')
  return <svg className="still-mark" width={size} height={size} viewBox="0 0 48 48" aria-hidden="true" focusable="false">
    <mask id={cut}>
      <rect width="48" height="48" fill="#fff" />
      <rect x="30.4" y="8.4" width="9.2" height="9.2" fill="#000" />
      <rect x="0" y="26" width="10" height="9" fill="#000" />
    </mask>
    <g mask={`url(#${cut})`}>
      <rect className="mark-orbit outer" x="2.6" y="2.6" width="42.8" height="42.8" />
      <rect className="mark-orbit" x="13" y="13" width="22" height="22" />
    </g>
    <rect className="mark-planet" x="19.5" y="19.5" width="9" height="9" />
    <rect className="mark-moon bright" x="32" y="10" width="6" height="6" />
    <rect className="mark-moon" x="3.5" y="27.5" width="5" height="5" />
  </svg>
}
