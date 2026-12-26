import { createContext, useContext } from 'react'
import type { LucideIcon } from 'lucide-react'

export const IconContext = createContext(1.5)
export function Icon({ glyph: Glyph, size = 15, className }: { glyph: LucideIcon; size?: number; className?: string }) {
  const strokeWidth = useContext(IconContext)
  return <Glyph size={size} strokeWidth={strokeWidth} className={className} aria-hidden="true" />
}
