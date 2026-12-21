import { CheckIcon, MicIcon, XIcon } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { InputGroupButton } from './components/ui/input-group'
import { Spinner } from './components/ui/spinner'
import { t } from './i18n'
import { LONGEST, record, words, type Recording } from './speech'

/** Records speech for the message box, and gives back the words. */
export function Speak({ onText, onError }: { onText: (text: string) => void; onError: (e: unknown) => void }) {
  const [state, setState] = useState<'idle' | 'asking' | 'recording' | 'reading'>('idle')
  const now = useRef<Recording>(undefined)
  const abort = useRef<AbortController>(undefined)
  const cancel = () => { abort.current?.abort(); now.current?.cancel(); now.current = undefined; setState('idle') }
  useEffect(() => () => { abort.current?.abort(); now.current?.cancel() }, [])

  const start = async () => {
    const stop = new AbortController()
    abort.current = stop
    onError(undefined)
    setState('asking')
    try {
      const r = await record()
      // The user has left meanwhile.
      if (stop.signal.aborted) return r.cancel()
      now.current = r
      setState('recording')
    } catch (e) {
      if (stop.signal.aborted) return
      setState('idle')
      onError(e)
    }
  }
  const finish = async () => {
    const r = now.current
    const { signal } = abort.current!
    if (!r) return
    now.current = undefined
    setState('reading')
    try {
      const text = await words(await r.stop(), signal)
      if (signal.aborted) return
      setState('idle')
      onText(text)
    } catch (e) {
      if (signal.aborted) return
      setState('idle')
      onError(e)
    }
  }

  if (state === 'idle' || state === 'asking') return <InputGroupButton size="icon-sm" className="rounded-full" aria-label={t.speak} title={t.speak} focusableWhenDisabled disabled={state === 'asking'} onClick={() => void start()}><MicIcon /></InputGroupButton>
  return (
    <div role="group" data-speaking aria-label={t.speak} className="flex shrink-0 items-center gap-1 rounded-full bg-muted ps-1 pe-0.5" onKeyDown={(e) => { if (e.key === 'Escape') { e.stopPropagation(); cancel() } }}>
      <InputGroupButton size="icon-xs" className="rounded-full" aria-label={t.cancel} title={t.cancel} onClick={cancel}><XIcon /></InputGroupButton>
      {state === 'recording' ? (
        <>
          <Meter recording={now.current!} onFull={() => void finish()} />
          <InputGroupButton autoFocus variant="default" size="icon-xs" className="rounded-full" aria-label={t.speakDone} title={t.speakDone} onClick={() => void finish()}><CheckIcon /></InputGroupButton>
        </>
      ) : <span role="status" className="flex items-center gap-1.5 pe-2 text-xs font-normal"><Spinner className="size-3.5" />{t.speakReading}</span>}
    </div>
  )
}

const BARS = 5

/** Shows that the microphone hears something, and for how long already. */
function Meter({ recording, onFull }: { recording: Recording; onFull: () => void }) {
  const [seconds, setSeconds] = useState(0)
  const bars = useRef<HTMLSpanElement>(null)
  const full = useRef(onFull)
  full.current = onFull
  useEffect(() => {
    const began = performance.now()
    const past = Array<number>(BARS).fill(0)
    const timer = setInterval(() => {
      past.shift()
      past.push(recording.level())
      past.forEach((x, i) => { (bars.current!.children[i] as HTMLElement).style.height = `${20 + 80 * x}%` })
      const s = Math.floor((performance.now() - began) / 1000)
      setSeconds(s)
      if (s >= LONGEST) { clearInterval(timer); full.current() }
    }, 100)
    return () => clearInterval(timer)
  }, [recording])
  return (
    <>
      <span ref={bars} aria-hidden className="flex h-4 items-center gap-0.5">{Array.from({ length: BARS }, (_, i) => <span key={i} className="w-0.5 rounded-full bg-destructive transition-[height] duration-100" style={{ height: '20%' }} />)}</span>
      <span role="timer" aria-label={t.recording} dir="ltr" className="px-1 text-xs font-normal tabular-nums">{Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, '0')}</span>
    </>
  )
}
