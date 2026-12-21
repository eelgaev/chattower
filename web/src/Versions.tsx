import { ChevronLeftIcon, ChevronRightIcon } from 'lucide-react'
import { useEffect, useState } from 'react'
import { call } from './api'
import { t } from './i18n'
import { IconButton } from './IconButton'
import { cn } from './lib/utils'
import type { Thread } from './useThread'

/** The versions of a chat that aren't shown: the message each goes on after (0 at the beginning), and its first message. */
export type Versions = [after: number, first: number][]

/** The other versions of a chat, read again when its messages changed and nothing is being written. Off while models are compared. */
export function useVersions(thread: Thread, on: boolean) {
  const [versions, setVersions] = useState<Versions>([])
  const key = thread.messages.map((m) => m.id ?? '').join(',')
  const idle = thread.phase === 'idle'
  useEffect(() => {
    const id = thread.id.current
    if (!on || id === null) return setVersions([])
    if (!idle) return
    let live = true
    call<Versions>('GET', `chats/${id}/versions`).then((v) => { if (live) setVersions(v) }, () => {}) // the chat still works without them
    return () => { live = false }
  }, [key, idle, on, thread.id])
  /** Shows the version that begins with message `first`. */
  const show = async (first: number) => {
    thread.setPhase('working')
    try {
      await call('POST', `chats/${thread.id.current}/switch`, { message: first })
      await thread.load()
    } catch (e) {
      thread.setError(e)
    } finally {
      thread.setPhase('idle')
    }
  }
  return { versions, show }
}

/** Where a message is among its versions: `nth` of `of`, and the first message of each, in order. Nothing if it has none. */
export function placeOf(versions: Versions, after: number | undefined, first: number | undefined): { nth: number; all: (number | undefined)[] } | undefined {
  if (after === undefined) return
  const others = versions.filter((v) => v[0] === after).map((v) => v[1])
  if (!others.length) return
  // Nothing after the message is shown: that is the newest place.
  const all = first === undefined ? [...others, undefined] : [...others, first].sort((a, b) => a - b)
  return { nth: all.indexOf(first) + 1, all }
}

/** `< 2/3 >`: goes to the version before or after this one. */
export function VersionSwitch({ nth, of, end, disabled, onStep }: { nth: number; of: number; /** Under a message of the user. */ end?: boolean; disabled?: boolean; onStep: (step: -1 | 1) => void }) {
  return (
    <div role="group" aria-label={t.versions} className={cn('flex items-center gap-0.5 text-sm text-muted-foreground tabular-nums', end ? 'self-end' : 'self-start')}>
      <IconButton label={t.previousVersion} size="icon-xs" disabled={disabled || nth <= 1} onClick={() => onStep(-1)}><ChevronLeftIcon className="rtl:rotate-180" /></IconButton>
      <span dir="ltr">{nth}/{of}</span>
      <IconButton label={t.nextVersion} size="icon-xs" disabled={disabled || nth >= of} onClick={() => onStep(1)}><ChevronRightIcon className="rtl:rotate-180" /></IconButton>
    </div>
  )
}
