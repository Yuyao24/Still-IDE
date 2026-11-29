/** Still's mark: a square planet inside two square orbits, with two small planets riding them.
 *  Drawn in the theme's colours: the planet in ink, the orbits and small planets softer. */
export function StillMark({ size = 20 }: { size?: number }) {
  return <svg className="still-mark" width={size} height={size} viewBox="0 0 48 48" aria-hidden="true" focusable="false">
    <rect className="mark-orbit outer" x="6" y="6" width="36" height="36" />
    <rect className="mark-orbit" x="13" y="13" width="22" height="22" />
    <rect className="mark-planet" x="19.5" y="19.5" width="9" height="9" />
    <rect className="mark-moon" x="32.5" y="10.5" width="5" height="5" />
    <rect className="mark-moon" x="4" y="28" width="4" height="4" />
  </svg>
}
