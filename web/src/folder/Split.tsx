import { useState, type KeyboardEvent, type PointerEvent } from 'react'
import { t } from '../i18n'

const [LEAST, USUAL] = [320, 420]
/** The editor needs some room too. */
const fit = (width: number, room: number) => Math.round(Math.max(LEAST, Math.min(width, Math.max(LEAST, room - 360))))

/** How wide the chat is next to the editor. */
export function useChatWidth() {
  const [width, setWidth] = useState(() => Number(localStorage.getItem('chat-width')) || USUAL)
  return [width, (w: number) => { setWidth(w); localStorage.setItem('chat-width', String(w)) }] as const
}

/** The line between the editor and the chat, which can be moved. */
export function Split({ width, onWidth }: { width: number; onWidth: (width: number) => void }) {
  const room = (e: { currentTarget: HTMLElement }) => e.currentTarget.parentElement!.getBoundingClientRect()
  const rtl = (e: { currentTarget: HTMLElement }) => getComputedStyle(e.currentTarget).direction === 'rtl'
  const move = (e: PointerEvent<HTMLDivElement>) => {
    if (!e.currentTarget.hasPointerCapture(e.pointerId)) return
    const { left, right, width } = room(e)
    onWidth(fit(rtl(e) ? e.clientX - left : right - e.clientX, width))
  }
  const key = (e: KeyboardEvent<HTMLDivElement>) => {
    const way = { ArrowLeft: 1, ArrowRight: -1 }[e.key]
    if (!way) return
    e.preventDefault()
    onWidth(fit(width + way * (rtl(e) ? -24 : 24), room(e).width))
  }
  return (
    <div role="separator" aria-orientation="vertical" aria-label={t.chatWidth} aria-valuenow={width} aria-valuemin={LEAST} tabIndex={0} onKeyDown={key}
      onPointerDown={(e) => { e.preventDefault(); e.currentTarget.setPointerCapture(e.pointerId) }} onPointerMove={move} onDoubleClick={() => onWidth(USUAL)}
      className="relative z-10 w-px shrink-0 cursor-col-resize touch-none bg-border outline-none after:absolute after:inset-y-0 after:-inset-x-1 hover:bg-primary focus-visible:bg-primary" />
  )
}
