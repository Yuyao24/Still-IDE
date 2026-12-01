import { useId } from 'react'

/** Still's mark: a hollow square planet inside two square orbits, which fade outward. Two small planets ride
 *  the orbits, each in a small gap cut from its line, so nothing touches. Drawn in the theme's colours. */
export function StillMark({ size = 20 }: { size?: number }) {
  const cut = useId().replace(/:/g, '')
  return <svg className="still-mark" width={size} height={size} viewBox="0 0 48 48" aria-hidden="true" focusable="false">
    <mask id={cut}>
      <rect width="48" height="48" fill="#fff" />
      <rect x="30.7" y="8.7" width="8.6" height="8.6" fill="#000" />
      <rect x="2.4" y="26.4" width="7.2" height="7.2" fill="#000" />
    </mask>
    <g mask={`url(#${cut})`}>
      <rect className="mark-orbit outer" x="6" y="6" width="36" height="36" />
      <rect className="mark-orbit" x="13" y="13" width="22" height="22" />
    </g>
    <rect className="mark-planet" x="19.5" y="19.5" width="9" height="9" />
    <rect className="mark-moon bright" x="32.5" y="10.5" width="5" height="5" />
    <rect className="mark-moon" x="4" y="28" width="4" height="4" />
  </svg>
}
