import { CheckIcon, CopyIcon, GitBranchPlusIcon, ImageDownIcon, InfoIcon, PencilIcon, RefreshCwIcon, ScrollTextIcon } from 'lucide-react'
import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import type { Answer, Block, Choice, Message, Model, Server, Source } from './api'
import { Sent } from './Attachments'
import { Cited } from './Citations'
import { Compacting, SummaryMark } from './Compact'
import { Bubble, BubbleContent } from './components/ui/bubble'
import { Button } from './components/ui/button'
import { Marker, MarkerContent, MarkerIcon } from './components/ui/marker'
import { Message as MessageRow, MessageContent, MessageFooter } from './components/ui/message'
import { MessageScroller, MessageScrollerButton, MessageScrollerContent, MessageScrollerItem, MessageScrollerProvider, MessageScrollerViewport, useMessageScroller } from './components/ui/message-scroller'
import { Spinner } from './components/ui/spinner'
import { copy, copyRich } from './copy'
import { ErrorText } from './ErrorText'
import { lang, t } from './i18n'
import { IconButton } from './IconButton'
import { cn } from './lib/utils'
import { MadeHere } from './Made'
import { Markdown } from './Markdown'
import { toHtml } from './rich'
import { Fill, Steps } from './Steps'
import { settled, type Thread, type Writer } from './useThread'
import { placeOf, VersionSwitch, type Versions } from './Versions'

function speedOf([tokens, ms]: [number, number]): string {
  const n = (tokens * 1000) / ms
  return t.speed(n < 10 ? n.toFixed(1) : String(Math.round(n)))
}
export const textOf = (m: Message) => settled(m.blocks).filter((b) => b.kind === 'text').map((b) => b.body).join('\n\n')

const NONE: Map<number, Source> = new Map()
/** Every web page found in this chat, by the number that replies cite. */
export function sourcesOf(messages: Message[]): Map<number, Source> {
  const all = messages.flatMap((m) => m.blocks).flatMap((b) => (b.kind === 'result' && (b.meta.sources as Source[])) || [])
  return all.length ? new Map(all.map((s) => [s.n, s])) : NONE
}

type Props = {
  thread: Thread
  servers: Server[]
  choice: Choice
  /** The model that is chosen now. */
  info?: Model
  /** Where the user chose another model, until it has answered. */
  switched?: number
  /** The message that was sent last slides in. */
  sent?: number
  /** Next to the same chat with another model. */
  beside?: boolean
  /** The user writes an older message again. */
  editing?: boolean
  onEdit?: (i: number) => void
  onRestore?: (i: number) => void
  /** Other versions of the messages, and how to show one: by its first message. */
  versions?: Versions
  onVersion?: (first: number) => void
  /** Copies the chat up to message `i` into a new one. */
  onFork?: (i: number) => void
  /** Lets a model sum up the chat so far, and undoes the summary `i`. */
  onCompact?: () => void
  onUncompact?: (i: number) => void
  /** The summary that is being written. */
  compacting?: string
  /** Below the newest message. */
  children?: ReactNode
}

/** The messages of a chat. */
export function ThreadView({ thread, servers, choice, info, switched, sent, beside, editing, onEdit: edit, onRestore, versions, onVersion, onFork: fork, onCompact: compact, onUncompact, compacting, children }: Props) {
  const { messages, phase, note, error, answer } = thread
  const known = useRef(NONE)
  const sources = useMemo(() => {
    const now = sourcesOf(messages)
    // The same map as before as long as nothing was found, so that old messages aren't drawn again.
    if (now.size !== known.current.size || [...now.keys()].some((n) => !known.current.has(n))) known.current = now
    return known.current
  }, [messages])
  /** Saves a picture of message `i`. */
  const draw = async (i: number) => {
    const m = messages[i]
    if (!m) return
    try {
      const { picture, save } = await import('./picture')
      save(await picture([m], m.role === 'assistant' ? sources : NONE), m.role === 'user' ? t.you : m.model ?? t.model, 'png')
    } catch (e) { thread.setError(e) }
  }
  /** Where message `i` is among its versions. The place after the newest message has versions too, after going back. */
  const placeAt = (i: number) => versions && placeOf(versions, i === 0 ? 0 : messages[i - 1]?.id, messages[i]?.id)
  const step = (i: number, by: -1 | 1) => {
    const place = placeAt(i)
    const to = place?.all[place.nth - 1 + by]
    if (to !== undefined) onVersion?.(to)
  }
  const acts = useRef({ redo: thread.redo, edit, answer, step, fork, compact, draw })
  acts.current = { redo: thread.redo, edit, answer, step, fork, compact, draw }
  const onRedo = useCallback((i: number) => void acts.current.redo(i), [])
  const onEdit = useCallback((i: number) => acts.current.edit?.(i), [])
  const onAllow = useCallback((a: Answer) => void acts.current.answer(a), [])
  const onPicture = useCallback((i: number) => void acts.current.draw(i), [])
  const onStep = useCallback((i: number, by: -1 | 1) => acts.current.step(i, by), [])
  const onFork = useCallback((i: number) => acts.current.fork?.(i), [])
  const onCompact = useCallback(() => acts.current.compact?.(), [])
  const idle = phase === 'idle'
  const tail = idle ? placeAt(messages.length) : undefined

  const nameOf = (w: Writer) => {
    const server = servers.find((s) => s.id === w.server_id)?.name
    if (!w.model) return server ?? t.model
    return server && server !== w.model ? t.onServer.replace('{model}', () => w.model!).replace('{server}', () => server) : w.model
  }
  /** Says where another model or server took over, before message `i`. */
  const checkpoint = (i: number): ReactNode => {
    // A summary sits between two messages: the mark comes after it.
    if (messages[i]?.role === 'summary') return null
    const before = messages[i - 1]?.role === 'summary' ? messages[i - 2] : messages[i - 1]
    if (before?.role !== 'assistant') return null
    const other = (w: Writer) => w.server_id !== before.server_id || (w.model !== null && w.model !== before.model)
    const next = messages.slice(i).find((m) => m.role === 'assistant')
    const now = { server_id: choice.server_id, model: info?.name ?? null }
    const writer = next ?? (switched === i ? now : undefined)
    if (!writer || !other(writer)) return null
    return (
      <MessageScrollerItem key={'c' + i} messageId={'c' + i}>
        <Marker variant="separator">
          <MarkerContent className="inline-flex max-w-[80%] flex-wrap items-center justify-center gap-2">
            <span className="min-w-0"><Fill text={t.continuesWith}>{nameOf(writer)}</Fill></span>
            {onRestore && idle && i < messages.length && <Button size="xs" variant="outline" aria-label={`${t.restore}: ${nameOf(writer)}`} onClick={() => onRestore(i)}>{t.restore}</Button>}
          </MarkerContent>
        </Marker>
      </MessageScrollerItem>
    )
  }

  const last = messages.at(-1)
  const end = last?.blocks.at(-1)
  const quiet = phase === 'waiting' || phase === 'loading' || last?.role !== 'assistant' || (end?.kind === 'result' && !end.meta.running)
  const writer = phase === 'working' && end?.kind === 'draft' ? last?.writer : undefined
  return (
    <MessageScrollerProvider autoScroll defaultScrollPosition="end">
      <Follow sent={sent} />
      <MessageScroller className="flex-1">
        <MessageScrollerViewport tabIndex={0} aria-label={t.messages} className="scrollbar-gutter-both outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset">
          <MessageScrollerContent className="mx-auto w-full max-w-3xl px-4 py-6">
            {messages.map((m, i) => {
              const place = m.id === undefined ? undefined : placeAt(i)
              const newest = i === messages.length - 1
              return (
                <Fragment key={i}>
                  {checkpoint(i)}
                  <MessageScrollerItem messageId={String(i)} scrollAnchor={m.role === 'user'} className={cn(m.role === 'user' && '-mb-6', m.id !== undefined && m.id === sent && 'animate-in fade-in slide-in-from-bottom-6 duration-300 motion-reduce:animate-none')}>
                    {m.role === 'summary'
                      ? <SummaryMark message={m} onUndo={idle && onUncompact ? () => onUncompact(i) : undefined} />
                      : <MessageView lang={lang} message={m} index={i} live={!idle && newest} idle={idle} last={newest} sources={m.role === 'assistant' ? sources : NONE} onRedo={!beside || newest ? onRedo : undefined} onEdit={edit && onEdit} onAllow={onAllow} onPicture={onPicture}
                          nth={place?.nth} of={place?.all.length} onStep={onVersion && onStep} onFork={fork && onFork} onCompact={newest && compact ? onCompact : undefined} />}
                  </MessageScrollerItem>
                </Fragment>
              )
            })}
            {tail && onVersion && <VersionSwitch nth={tail.nth} of={tail.all.length} onStep={(by) => step(messages.length, by)} />}
            {checkpoint(messages.length)}
            <div className="flex flex-col gap-3 empty:hidden">
              <div role="status" className="flex flex-col gap-3 empty:hidden">
                {!idle && writer && <Marker><MarkerIcon><Spinner /></MarkerIcon><MarkerContent className="shimmer"><Fill text={t.writingNow}>{String(writer.by)}</Fill></MarkerContent></Marker>}
                {!idle && quiet && <Marker><MarkerIcon><Spinner /></MarkerIcon><MarkerContent className="shimmer">{t[phase]}</MarkerContent></Marker>}
                {note && <Marker><MarkerIcon><InfoIcon /></MarkerIcon><MarkerContent>{t[note]}{note === 'shortened' && idle && compact && <Button size="xs" variant="outline" className="ms-2" onClick={compact}>{t.compactOlder}</Button>}</MarkerContent></Marker>}
                {compacting !== undefined && <Compacting text={compacting} />}
              </div>
              <ErrorText error={error} />
              {children}
              {idle && last?.role === 'user' && !editing && <Button variant="outline" className="self-start" onClick={() => void answer()}><RefreshCwIcon data-icon="inline-start" />{t.retry}</Button>}
            </div>
          </MessageScrollerContent>
        </MessageScrollerViewport>
        <MessageScrollerButton />
      </MessageScroller>
    </MessageScrollerProvider>
  )
}

/** Shows a message that was sent, wherever the user has scrolled to. */
function Follow({ sent }: { sent?: number }) {
  const { scrollToEnd } = useMessageScroller()
  useEffect(() => { if (sent !== undefined) scrollToEnd() }, [sent, scrollToEnd])
  return null
}

/** `lang` is only there to draw the message again in another language. */
type ViewProps = {
  lang: string; message: Message; index: number; live: boolean; idle: boolean; last: boolean; sources: Map<number, Source>; /** Whose questions these are, if not the user's. */ by?: string; onRedo?: (i: number) => void; onEdit?: (i: number) => void; onAllow?: (answer: Answer) => void; /** Saves a picture of it. */ onPicture?: (i: number) => void
  /** It is version `nth` of `of`. */
  nth?: number; of?: number; onStep?: (i: number, by: -1 | 1) => void
  onFork?: (i: number) => void; onCompact?: () => void
}
export const MessageView = memo(function MessageView({ message: m, index, live, idle, last, sources, by, onRedo, onEdit, onAllow, onPicture, nth, of, onStep, onFork, onCompact }: ViewProps) {
  const [copied, setCopied] = useState(false)
  // Replies keep their headings, lists, code and tables where they are pasted. What people wrote is plain text.
  const press = async () => {
    const text = textOf(m)
    setCopied(await (m.role === 'user' ? copy(text) : copyRich(text, toHtml(text))))
    setTimeout(() => setCopied(false), 1500)
  }
  const user = m.role === 'user'
  const text = textOf(m)
  const blocks = live ? m.blocks : settled(m.blocks)
  const writer = blocks.findLast((b) => b.kind === 'text' && b.meta.by)?.meta.by
  return (
    <MessageRow align={user ? 'end' : 'start'} role="article" aria-label={user ? by ?? t.yourMessage : m.model ?? t.model} className="text-base">
      <MessageContent>
        {user ? (
          <>
            <Sent blocks={m.blocks} />
            {text && <Bubble variant="muted" align="end"><BubbleContent dir="auto" className="text-base whitespace-pre-wrap">{text}</BubbleContent></Bubble>}
          </>
        ) : parts(blocks).map(([from, to]) => {
          const b = blocks[from]!
          return isStep(b)
            ? (
              <Fragment key={from}>
                <Steps blocks={blocks} from={from} to={to} live={live && to === blocks.length && !m.writer} writing={live} onAllow={idle && last ? onAllow : undefined} />
                <MadeHere blocks={blocks} from={from} to={to} live={live} />
              </Fragment>
            )
            : <Markdown key={from} text={b.body} sources={sources} />
        })}
        {!live && !user && <Cited text={text} sources={sources} />}
        {!live && nth !== undefined && of !== undefined && onStep && <VersionSwitch nth={nth} of={of} end={user} disabled={!idle} onStep={(by) => onStep(index, by)} />}
        {live && m.speed && <MessageFooter className="px-0 font-normal tabular-nums">{speedOf(m.speed)}</MessageFooter>}
        {!live && (
          <MessageFooter className={cn('gap-0.5 px-0 transition-opacity', !last && 'opacity-0 group-focus-within/message:opacity-100 group-hover/message:opacity-100 pointer-coarse:opacity-100')}>
            {text && <IconButton label={copied ? t.copied : t.copy} onClick={() => void press()}>{copied ? <CheckIcon /> : <CopyIcon />}</IconButton>}
            {text && onPicture && <IconButton label={t.savePicture} onClick={() => onPicture(index)}><ImageDownIcon /></IconButton>}
            {idle && !user && onRedo && <IconButton label={t.redo} hint={t.redoHint} onClick={() => onRedo(index)}><RefreshCwIcon /></IconButton>}
            {idle && user && m.id !== undefined && onEdit && <IconButton label={t.edit} onClick={() => onEdit(index)}><PencilIcon /></IconButton>}
            {idle && m.id !== undefined && onFork && <IconButton label={t.fork} hint={t.forkHint} onClick={() => onFork(index)}><GitBranchPlusIcon /></IconButton>}
            {idle && !user && onCompact && <IconButton label={t.compact} hint={t.compactHint} onClick={onCompact}><ScrollTextIcon /></IconButton>}
            {m.model && <bdi className="truncate ps-1.5 font-normal">{m.model}</bdi>}
            {!!writer && <span className="flex min-w-0 font-normal" title={t.mixed}><span className="px-1">+</span><bdi className="truncate">{String(writer)}</bdi></span>}
            {!user && m.speed && m.speed[1] > 0 && <span className="shrink-0 ps-1.5 font-normal tabular-nums" title={t.tokensIn(m.speed[0], Math.round(m.speed[1] / 100) / 10)}>{speedOf(m.speed)}</span>}
          </MessageFooter>
        )}
      </MessageContent>
    </MessageRow>
  )
})

/** Some models write empty lines between two tools. They belong to the steps. */
const isStep = (b: Block) => b.kind !== 'text' || !b.body.trim()
/** Every text by itself, and everything between two texts together. */
function parts(blocks: Block[]): [from: number, to: number][] {
  const all: [number, number][] = []
  blocks.forEach((b, i) => {
    const before = all.at(-1)
    if (before && isStep(b) && isStep(blocks[i - 1]!)) before[1] = i + 1
    else all.push([i, i + 1])
  })
  return all
}
