// The hint of a control marked `data-tip`: what it does and its shortcut. One hint for the whole window: the first
// takes a moment to appear, and from then on it glides along to the next control instead of making you wait again.
const wait = 350, stayWarm = 300

export function installHints() {
  const hint = document.createElement('div')
  hint.className = 'hint'
  hint.setAttribute('aria-hidden', 'true')
  document.body.append(hint)
  let target: HTMLElement | null = null, row: Element | null = null
  let timer: ReturnType<typeof setTimeout> | undefined, warmUntil = 0
  const shown = () => hint.classList.contains('is-shown')

  function show() {
    if (!target?.isConnected) { hide(); return }
    const slides = shown() && row === target.parentElement
    row = target.parentElement
    const text = document.createElement('span')
    text.textContent = target.dataset.tip ?? ''
    hint.replaceChildren(text)
    const box = target.getBoundingClientRect(), width = Math.ceil(text.getBoundingClientRect().width)
    // In the sidebar it starts at the sidebar's edge rather than outside it.
    const least = target.closest('.side-tabs')?.getBoundingClientRect().left ?? 6
    const left = Math.round(Math.min(Math.max(least, box.left + box.width / 2 - width / 2), innerWidth - width - 6))
    hint.classList.toggle('is-gliding', slides)
    if (!slides) { hint.classList.remove('is-shown'); hint.style.transition = 'none' }
    hint.style.setProperty('--x', left + 'px')
    hint.style.top = Math.round(box.bottom + 8) + 'px'
    hint.style.width = width + 'px'
    // Where it starts has to be known before it may move.
    if (!slides) { void hint.offsetWidth; hint.style.transition = '' }
    hint.classList.add('is-shown')
  }
  function hide() {
    clearTimeout(timer)
    if (shown()) warmUntil = performance.now() + stayWarm
    hint.classList.remove('is-shown', 'is-gliding')
    target = null
  }
  function over(next: HTMLElement | null, now = false) {
    if (next === target) return
    clearTimeout(timer)
    if (!next) { hide(); return }
    const warm = shown() || performance.now() < warmUntil
    target = next
    if (warm || now) show()
    else timer = setTimeout(show, wait)
  }
  const tipped = (event: Event) => event.target instanceof Element ? event.target.closest<HTMLElement>('[data-tip]') : null
  document.addEventListener('pointerover', event => { if (event.pointerType === 'mouse') over(tipped(event)) }, { passive: true })
  document.documentElement.addEventListener('pointerleave', () => over(null))
  document.addEventListener('focusin', event => { const next = tipped(event); if (next?.matches(':focus-visible')) over(next); else if (!next?.matches(':hover')) over(null) })
  document.addEventListener('focusout', () => { if (!target?.matches(':hover')) over(null) })
  // A press answers the question; what the control does may also change its hint.
  const pressed = () => { if (target) { hide(); warmUntil = 0 } }
  document.addEventListener('pointerdown', pressed, true)
  document.addEventListener('keydown', event => { if (event.key !== 'Tab') pressed() }, true)
  window.addEventListener('blur', hide)
}
