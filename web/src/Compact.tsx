import { ScrollTextIcon } from 'lucide-react'
import { useRef, useState } from 'react'
import { call, stream, type Message, type Source } from './api'
import { Button } from './components/ui/button'
import { Marker, MarkerContent, MarkerIcon } from './components/ui/marker'
import { t } from './i18n'
import { Markdown } from './Markdown'
import type { Thread } from './useThread'

const NO_SOURCES = new Map<number, Source>()

/** Lets a model sum up a long chat. While it writes, `text` is what it wrote so far. */
export function useCompact(thread: Thread) {
  const [text, setText] = useState<string>()
  const abort = useRef<AbortController>(undefined)
  const compact = async () => {
    const stop = new AbortController()
    abort.current = stop
    thread.setError(undefined)
    thread.setPhase('working')
    setText('')
    try {
      await stream(`chats/${thread.id.current}/compact`, {}, stop.signal, (e) => {
        if (e.waiting !== undefined) thread.setPhase(e.waiting ? 'waiting' : 'working')
        if (e.summary) setText((t) => (t ?? '') + e.summary)
      })
      await thread.load()
    } catch (e) {
      if (!stop.signal.aborted) thread.setError(e)
    } finally {
      setText(undefined)
      thread.setPhase('idle')
    }
  }
  /** Models get the messages before the summary `i` of the list again. */
  const undo = async (i: number) => {
    try {
      await call('POST', `chats/${thread.id.current}/uncompact`, { message: thread.messages[i]!.id })
      thread.setMessages((all) => all.filter((_, n) => n !== i))
    } catch (e) {
      thread.setError(e)
    }
  }
  return { text, compact, undo, stop: () => abort.current?.abort() }
}

/** Where models begin to get a summary in place of the messages above it. */
export function SummaryMark({ message, onUndo }: { message: Message; onUndo?: () => void }) {
  const [open, setOpen] = useState(false)
  const text = message.blocks.map((b) => b.body).join('')
  const tokens = message.speed?.[0] ?? 0
  return (
    <div className="flex flex-col gap-2">
      <Marker variant="separator">
        <MarkerContent className="inline-flex max-w-[80%] flex-wrap items-center justify-center gap-2">
          <ScrollTextIcon className="size-4 shrink-0" />
          <span className="min-w-0">{t.summarized}</span>
          {tokens > 0 && <span className="tabular-nums">· {t.summaryTokens(tokens)}</span>}
          <Button size="xs" variant="outline" aria-expanded={open} onClick={() => setOpen(!open)}>{open ? t.hideSummary : t.showSummary}</Button>
          {onUndo && <Button size="xs" variant="outline" title={t.undoSummaryHint} onClick={onUndo}>{t.undoSummary}</Button>}
        </MarkerContent>
      </Marker>
      {open && <div dir="auto" className="rounded-xl border bg-muted/40 px-4 py-3 text-sm"><Markdown text={text} sources={NO_SOURCES} /></div>}
    </div>
  )
}

/** The summary while it is being written. */
export function Compacting({ text }: { text: string }) {
  return (
    <div className="flex flex-col gap-2">
      <Marker><MarkerIcon><ScrollTextIcon /></MarkerIcon><MarkerContent className="shimmer">{t.compacting}</MarkerContent></Marker>
      {text && <div dir="auto" className="max-h-64 overflow-y-auto rounded-xl border bg-muted/40 px-4 py-3 text-sm text-muted-foreground"><Markdown text={text} sources={NO_SOURCES} /></div>}
    </div>
  )
}
