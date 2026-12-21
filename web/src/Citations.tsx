import { ArrowUpRightIcon, DownloadIcon, FileCodeIcon, FileTextIcon, GlobeIcon } from 'lucide-react'
import type { Source } from './api'
import { Badge } from './components/ui/badge'
import { HoverCard, HoverCardContent, HoverCardTrigger } from './components/ui/hover-card'
import { Trace, TraceCollapsible, TraceCollapsibleContent, TraceCollapsibleTrigger, TraceDescription, TraceIcon, TraceLine, TraceTitle } from './components/ui/trace'
import { t } from './i18n'

const host = (url: string) => { try { return new URL(url).host.replace(/^www\./, '') } catch { return url } }
/** Files of a project have an address in this app. */
const isFile = (s: Source) => s.url.startsWith('/')
const link = (s: Source) => (isFile(s) ? { href: s.url, download: s.title } : { href: s.url, target: '_blank', rel: 'noopener noreferrer' })

/** A source in the sentence it supports. A tap opens the page or saves the file, so it also works without a mouse. */
export function Citation({ source }: { source: Source }) {
  return (
    <HoverCard>
      <HoverCardTrigger delay={100} closeDelay={100} render={<Badge variant="secondary" className="mx-0.5 max-w-40 align-middle" render={<a {...link(source)} />} />}>
        {isFile(source) ? <><FileTextIcon data-icon="inline-start" /><bdi className="truncate">{source.title}</bdi></> : source.code ? <><FileCodeIcon data-icon="inline-start" /><span dir="ltr" className="truncate">{source.title.split('/').at(-1)}</span><span className="sr-only"> {t.newTab}</span></> : <><span dir="ltr" className="truncate">{host(source.url)}</span><span className="sr-only"> {t.newTab}</span></>}
      </HoverCardTrigger>
      <HoverCardContent className="flex flex-col gap-1">
        <span dir="auto" className="font-medium wrap-break-word">{source.title || host(source.url)}</span>
        {source.code ? <span dir="ltr" className="line-clamp-5 font-mono text-xs wrap-anywhere whitespace-pre-wrap text-muted-foreground">{source.text}</span> : isFile(source) ? <span dir="auto" className="line-clamp-5 text-xs wrap-anywhere whitespace-pre-wrap text-muted-foreground">{source.text}</span> : <span dir="ltr" className="truncate text-xs text-muted-foreground">{source.url}</span>}
      </HoverCardContent>
    </HoverCard>
  )
}

/** Links to web pages, each with the name of its site, and to files. */
export function Links({ sources }: { sources: Source[] }) {
  return (
    <Trace>
      {sources.map((s) => (
        <a key={s.n} {...link(s)}>
          <TraceLine>
            <TraceIcon>{s.code ? <FileCodeIcon /> : isFile(s) ? <FileTextIcon /> : <GlobeIcon />}</TraceIcon>
            <TraceTitle><bdi>{s.title || host(s.url)}</bdi>{!isFile(s) && <span className="sr-only"> {t.newTab}</span>}</TraceTitle>
            {!isFile(s) && <TraceDescription className="max-w-40 truncate max-sm:hidden"><bdi>{host(s.url)}</bdi></TraceDescription>}
            <TraceIcon>{isFile(s) ? <DownloadIcon /> : <ArrowUpRightIcon />}</TraceIcon>
          </TraceLine>
        </a>
      ))}
    </Trace>
  )
}

/** The pages and files a reply cites, at its end. */
export function Cited({ text, sources }: { text: string; sources: Map<number, Source> }) {
  if (!sources.size) return null
  const numbers = new Set([...text.matchAll(/\[(\d+)\]/g)].map((m) => Number(m[1])))
  // The same page can be found twice.
  const pages = new Map([...numbers].flatMap((n) => sources.get(n) ?? []).map((s) => [s.url, s]))
  if (!pages.size) return null
  return (
    <Trace>
      <TraceCollapsible>
        <TraceCollapsibleTrigger>
          <TraceLine><TraceIcon>{[...pages.values()].every((s) => s.code) ? <FileCodeIcon /> : [...pages.values()].every(isFile) ? <FileTextIcon /> : <GlobeIcon />}</TraceIcon><TraceTitle>{t.sources(pages.size)}</TraceTitle></TraceLine>
        </TraceCollapsibleTrigger>
        <TraceCollapsibleContent><Links sources={[...pages.values()]} /></TraceCollapsibleContent>
      </TraceCollapsible>
    </Trace>
  )
}
