// What Settings gives the editor to write with: your own snippets and the words and English of the spell check.
// Kept apart from the editor, so Home can start without loading it.
export interface Snippet { prefix: string; body: string; description: string; language: string }
/** Which English: British and American both count as correct (the default), or just one of them. */
export type SpellVariant = 'both' | 'uk' | 'us'
export interface Writing { snippets: Snippet[]; spellVariant: SpellVariant; spellWords: string[] }

let current: Writing = { snippets: [], spellVariant: 'both', spellWords: [] }
let follow: ((writing: Writing) => void) | null = null

export const writing = () => current
export function setWriting(next: Writing) { current = next; follow?.(next) }
/** The spell check hears of the settings there are, and of each change. */
export function followWriting(listener: (writing: Writing) => void) { follow = listener; listener(current) }
