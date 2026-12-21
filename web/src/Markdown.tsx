import { lexer, type Token, type Tokens } from 'marked'
import { createContext, createElement, memo, useContext, useEffect, useMemo, useState, useSyncExternalStore, type ReactNode } from 'react'
import { codeLook, codeTheme } from './codeThemes'
import { onTheme } from './theme'
import { ApiError, type Source } from './api'
import { Citation } from './Citations'
import { Checkbox } from './components/ui/checkbox'
import { Button } from './components/ui/button'
import { CodeBlock, CodeBlockActions, CodeBlockContent, CodeBlockCopyButton, CodeBlockHeader, CodeBlockTitle } from './components/ui/code-block'
import { Separator } from './components/ui/separator'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from './components/ui/table'
import { ErrorText } from './ErrorText'
import { Folder } from './folder/workspace'
import { t } from './i18n'
import { cn } from './lib/utils'
import { Page, ReactPage, useDiagram, useSvg } from './Preview'

// Replies are untrusted: they become React elements, never HTML. HTML inside of them shows as text.

/** Web pages that `[3]` can stand for. */
const Sources = createContext<Map<number, Source> | undefined>(undefined)

export const Markdown = memo(function Markdown({ text, sources, className }: { text: string; sources?: Map<number, Source>; className?: string }) {
  const tokens = useMemo(() => lexer(text, { gfm: true, breaks: true }), [text])
  return <Sources value={sources}><div className={cn('markdown', className)}>{tokens.map((k, i) => <Block key={i} raw={k.raw} token={k} />)}</div></Sources>
})

// While a reply is written only its last block changes, so only that one is drawn again.
const Block = memo(function Block({ token }: { raw: string; token: Token }) {
  return <>{block(token)}</>
}, (a, b) => a.raw === b.raw && a.token.type === b.token.type)

function block(token: Token, key?: number): ReactNode {
  const k = token as Tokens.Generic
  switch (k.type) {
    case 'space': case 'def': return null
    case 'heading': return createElement(`h${Math.min(6, k.depth + 1)}`, { key, dir: 'auto' }, inline(k.tokens))
    case 'paragraph': return <p key={key} dir="auto">{inline(k.tokens)}</p>
    case 'code': return <Code key={key} text={k.text} language={(k.lang ?? '').trim().split(/\s/)[0] ?? ''} path={pathIn(k.lang ?? '')} closed={/\n[ \t]*(```+|~~~+)\s*$/.test(k.raw)} />
    case 'blockquote': return <blockquote key={key} dir="auto">{k.tokens?.map(block)}</blockquote>
    case 'hr': return <Separator key={key} className="my-2" />
    case 'list': {
      const items = (k as Tokens.List).items.map((item, i) => (
        <li key={i} className={item.task ? 'task' : undefined}>
          {item.task && <Checkbox checked={!!item.checked} disabled className="translate-y-0.5" />}
          {item.tokens.map((x, n) => (x.type === 'text' ? <span key={n}>{inline((x as Tokens.Text).tokens ?? [x])}</span> : x.type === 'checkbox' ? null : block(x, n)))}
        </li>
      ))
      return k.ordered ? <ol key={key} dir="auto" start={Number(k.start) || 1}>{items}</ol> : <ul key={key} dir="auto">{items}</ul>
    }
    case 'table': {
      const table = k as Tokens.Table
      const side = (i: number) => ({ textAlign: table.align[i] ?? 'start' }) as const
      return (
        <div key={key} dir="auto" className="overflow-hidden rounded-lg border">
          <Table>
            <TableHeader><TableRow>{table.header.map((c, i) => <TableHead key={i} dir="auto" style={side(i)}>{inline(c.tokens)}</TableHead>)}</TableRow></TableHeader>
            <TableBody>{table.rows.map((row, n) => <TableRow key={n}>{row.map((c, i) => <TableCell key={i} dir="auto" style={side(i)}>{inline(c.tokens)}</TableCell>)}</TableRow>)}</TableBody>
          </Table>
        </div>
      )
    }
    case 'html': return <p key={key} dir="auto" className="whitespace-pre-wrap">{k.raw}</p>
    default: return <p key={key} dir="auto">{inline(k.tokens ?? [k])}</p>
  }
}

function inline(tokens: Token[] | undefined): ReactNode {
  return tokens?.map((token, i) => {
    const k = token as Tokens.Generic
    switch (k.type) {
      case 'strong': return <strong key={i}>{inline(k.tokens)}</strong>
      case 'em': return <em key={i}>{inline(k.tokens)}</em>
      case 'del': return <del key={i}>{inline(k.tokens)}</del>
      case 'br': return <br key={i} />
      case 'codespan': return <code key={i} dir="ltr">{k.text}</code>
      case 'link': return <Link key={i} href={k.href}>{inline(k.tokens)}</Link>
      // A picture from elsewhere would tell its server who reads this chat.
      case 'image': return <Link key={i} href={k.href}>{k.text || k.href}</Link>
      case 'text': return k.tokens ? <span key={i}>{inline(k.tokens)}</span> : <Text key={i} text={decode(k.text)} />
      case 'escape': return k.text
      default: return k.raw
    }
  })
}

/** Plain text, with links for the sources it cites. */
function Text({ text }: { text: string }) {
  const sources = useContext(Sources)
  if (!sources?.size || !text.includes('[')) return text
  return text.split(/(\[\d+\])/).map((s, i) => {
    const source = i % 2 ? sources.get(Number(s.slice(1, -1))) : undefined
    return source ? <Citation key={i} source={source} /> : s
  })
}

function Link({ href, children }: { href: string; children: ReactNode }) {
  if (!/^(https?:\/\/|mailto:)/i.test(href)) return <>{children}</>
  return <a href={href} target="_blank" rel="noopener noreferrer" title={href}>{children}</a>
}

/** Turns "&amp;" into "&". A textarea reads entities but never tags. */
function decode(s: string): string {
  if (!s.includes('&')) return s
  const e = document.createElement('textarea')
  e.innerHTML = s.replaceAll('<', '&lt;')
  return e.value
}

/** Models can name the file after the language. */
const pathIn = (info: string) => /^\S+\s+([^\s{}=][^{}=]*)$/.exec(info.trim())?.[1]

/** Code blocks that can be a React component. */
const REACT = /^(jsx|tsx|react|js|javascript|ts|typescript)$/

let highlighter: typeof import('./highlight') | undefined

/** Loads what colors code, so that a picture of it is complete at once. */
export async function readyToDraw() { highlighter ??= await import('./highlight').catch(() => undefined) }

const Code = memo(function Code({ text, language, path, closed }: { text: string; language: string; path?: string; /** It is complete. */ closed: boolean }) {
  const colors = useSyncExternalStore(onTheme, codeTheme)
  const [ready, setReady] = useState(!!highlighter)
  useEffect(() => {
    if (!ready) import('./highlight').then((m) => { highlighter = m; setReady(true) }, () => {}) // without it, code is just not colored
  }, [ready])
  const html = useMemo(() => (ready && language && text.length < 100_000 ? highlighter?.highlight(text, language) : undefined), [ready, text, language])
  // Diagrams and SVG pictures are drawn at once. Pages and React components run code, so they wait until somebody wants to see them.
  const kind = language.toLowerCase()
  const diagram = useDiagram(kind === 'mermaid' ? text : undefined)
  const svg = useSvg((kind === 'svg' || kind === 'xml') && /^\s*(<\?xml[^>]*>\s*)?(<!--[^]*?-->\s*|<!doctype[^>]*>\s*)*<svg[\s>]/i.test(text) ? text : undefined, closed)
  const react = REACT.test(kind) && /^\s*export\s+default\b/m.test(text) && (kind.includes('x') || kind === 'react' || /from\s+['"]react['"]/.test(text))
  const page = kind === 'html' || react
  const [wanted, setWanted] = useState(kind === 'mermaid' || kind === 'svg' || kind === 'xml')
  const picture = diagram ?? svg.src
  const shown = wanted && (page || !!picture || svg.broken)
  const [error, setError] = useState<unknown>()
  return (
    <CodeBlock dir="ltr" {...codeLook(colors)} className="bg-background dark:bg-background">
      <CodeBlockHeader>
        <CodeBlockTitle>{path ?? language}</CodeBlockTitle>
        <CodeBlockActions>
          {path && closed && <Apply path={path} text={text} onError={setError} />}
          {(page || picture || svg.broken) && <Button variant="ghost" size="xs" onClick={() => setWanted(!wanted)}>{shown ? t.code : t.preview}</Button>}
          <CodeBlockCopyButton value={text} />
        </CodeBlockActions>
      </CodeBlockHeader>
      {error !== undefined && <div dir="auto" className="px-3 pt-3"><ErrorText error={error} /></div>}
      {shown && react ? <div className="mt-3 border-t"><ReactPage code={text} typescript={kind.startsWith('t')} /></div>
        : shown && page ? <div className="mt-3 border-t"><Page html={text} /></div>
        : shown && svg.broken ? <p role="alert" className="p-3 text-sm text-destructive">{t.svgBroken}</p>
        : shown ? <div className="overflow-auto p-3"><img src={picture} alt={diagram ? t.diagram : t.picture} className="mx-auto max-h-[75svh] max-w-full" /></div>
        : <CodeBlockContent>{html === undefined ? text : <span dangerouslySetInnerHTML={{ __html: html }} />}</CodeBlockContent>}
    </CodeBlock>
  )
})

/** Puts code into a file of the open folder, where the user looks at it before it is saved. */
function Apply({ path, text, onError }: { path: string; text: string; onError: (e: unknown) => void }) {
  const space = useContext(Folder)
  const [done, setDone] = useState(false)
  if (!space) return null
  const go = async () => {
    onError(undefined)
    const said = await import('./folder/tools').then((m) => m.apply(space, path, text)).catch((e: unknown) => ({ text: String(e), bad: true }))
    if (said.bad) return onError(new ApiError('folder_apply'))
    await space.open(said.text)
    setDone(true)
  }
  return <Button variant="outline" size="xs" onClick={() => void go()}>{done ? t.applied : t.apply}</Button>
}
