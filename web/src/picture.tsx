import { PaperclipIcon } from 'lucide-react'
import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { ApiError, type Message, type Source } from './api'
import { Bubble, BubbleContent } from './components/ui/bubble'
import { Message as MessageRow, MessageContent } from './components/ui/message'
import { lang, t } from './i18n'
import { Markdown, readyToDraw } from './Markdown'
import { settled } from './useThread'

/** Width of a picture in CSS pixels; it gets twice as many real ones where it fits. */
const WIDTH = 760
/** Browsers can't draw pictures much higher than this. */
const MOST = 32_000

/** What a picture shows: what was written and the names of files, without thinking and tools. */
function Sheet({ title, messages, sources }: { title?: string; messages: Message[]; sources: Map<number, Source> }) {
  return (
    <div dir={lang === 'he' ? 'rtl' : 'ltr'} className="flex flex-col gap-6 bg-background p-8 text-foreground" style={{ width: WIDTH }}>
      {title && <h1 dir="auto" className="text-2xl font-semibold wrap-anywhere">{title}</h1>}
      {messages.map((m, i) => {
        const blocks = settled(m.blocks)
        const text = blocks.filter((b) => b.kind === 'text').map((b) => b.body).join('\n\n')
        const files = blocks.flatMap((b) => (b.kind === 'file' ? [b.body] : b.kind === 'result' && b.meta.made ? [(b.meta.made as { name: string }).name] : []))
        const user = m.role === 'user'
        return (
          <MessageRow key={i} align={user ? 'end' : 'start'} className="text-base">
            <MessageContent>
              <bdi className="text-sm font-medium text-muted-foreground">{user ? t.you : m.model ?? t.model}</bdi>
              {files.length > 0 && (
                <div className="flex flex-wrap gap-2">
                  {files.map((f, n) => <span key={n} className="inline-flex max-w-full items-center gap-1.5 rounded-md border px-2 py-1 text-sm"><PaperclipIcon className="size-3.5 shrink-0" /><bdi className="truncate">{f}</bdi></span>)}
                </div>
              )}
              {text && (user
                ? <Bubble variant="muted" align="end"><BubbleContent dir="auto" className="text-base whitespace-pre-wrap">{text}</BubbleContent></Bubble>
                : <Markdown text={text} sources={sources} />)}
            </MessageContent>
          </MessageRow>
        )
      })}
    </div>
  )
}

/** Draws messages where nobody sees them, and makes a PNG picture of them. */
export async function picture(messages: Message[], sources: Map<number, Source>, title?: string): Promise<Blob> {
  const [{ domToBlob }] = await Promise.all([import('modern-screenshot'), readyToDraw()])
  const host = document.createElement('div')
  host.style.cssText = 'position:fixed;top:0;inset-inline-start:-100000px;pointer-events:none'
  host.setAttribute('aria-hidden', 'true')
  document.body.append(host)
  const root = createRoot(host)
  try {
    flushSync(() => root.render(<Sheet title={title} messages={messages} sources={sources} />))
    await document.fonts.ready
    // Diagrams are drawn a moment later.
    if (messages.some((m) => m.blocks.some((b) => /```\s*mermaid/i.test(b.body)))) await new Promise((ok) => setTimeout(ok, 1500))
    await new Promise((ok) => requestAnimationFrame(() => requestAnimationFrame(ok)))
    const sheet = host.firstElementChild as HTMLElement
    const height = sheet.offsetHeight
    const scale = Math.min(2, MOST / height)
    if (scale < 0.75) throw new ApiError('picture_too_long')
    const background = getComputedStyle(sheet).backgroundColor
    // Buttons, like those that copy code, mean nothing in a picture.
    const blob = await domToBlob(sheet, { scale, backgroundColor: background, filter: (n) => !(n instanceof HTMLButtonElement) })
    if (!blob) throw new ApiError('picture_failed')
    return blob
  } finally {
    root.unmount()
    host.remove()
  }
}

/** Saves a file on the user's device. */
export function save(blob: Blob, name: string, extension: string) {
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  // Windows doesn't allow these in the name of a file.
  a.download = `${name.replace(/[\\/:*?"<>|\p{Cc}]+/gu, ' ').trim().slice(0, 100) || 'chat'}.${extension}`
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 60_000)
}
