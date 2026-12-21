import { MessageSquarePlusIcon, Trash2Icon } from 'lucide-react'
import { useCallback, useEffect, useMemo, useState } from 'react'
import { ApiError, call, type Comment, type Message, type Shared, type User } from './api'
import { MessageView, sourcesOf } from './Thread'
import { Avatar, AvatarFallback } from './components/ui/avatar'
import { Button } from './components/ui/button'
import { Spinner } from './components/ui/spinner'
import { ErrorText } from './ErrorText'
import { AreaField, Submit, Sure, useWork } from './forms'
import { lang, t } from './i18n'
import { IconButton } from './IconButton'
import { Logo } from './Logo'

/** A chat that somebody shared, to read and to comment. */
export function SharedPage({ link, user, onSignIn }: { link: string; user: User | null; /** Only people with an account may see this, or they want to comment. */ onSignIn: () => void }) {
  const [about, setAbout] = useState<Shared>()
  const [messages, setMessages] = useState<Message[]>()
  const [comments, setComments] = useState<Comment[]>([])
  const [error, setError] = useState<unknown>()
  const known = user !== null
  const loadComments = useCallback(async () => setComments(await call<Comment[]>('GET', `shared/${link}/comments`)), [link])
  useEffect(() => {
    const load = async () => {
      const about = await call<Shared>('GET', `shared/${link}`)
      setAbout(about)
      document.title = about.title || t.untitled
      setMessages(await call<Message[]>('GET', `shared/${link}/messages`))
      if (known) await loadComments()
    }
    load().catch((e) => { if (e instanceof ApiError && e.code === 'signed_out' && !known) onSignIn(); else setError(e) })
  }, [link, known, loadComments, onSignIn])
  const sources = useMemo(() => sourcesOf(messages ?? []), [messages])
  return (
    <div className="flex h-svh flex-col">
      <header className="flex h-14 shrink-0 items-center gap-3 border-b px-4">
        <a href="/" aria-label={t.openApp} className="rounded-md outline-none focus-visible:ring-3 focus-visible:ring-ring/50"><Logo className="size-7" /></a>
        <div className="min-w-0 flex-1">
          <h1 className="truncate text-sm font-medium"><bdi>{about && (about.title || t.untitled)}</bdi></h1>
          {about?.by && <p className="truncate text-xs text-muted-foreground">{t.sharedBy} <bdi>{about.by}</bdi></p>}
        </div>
        {known ? <Button variant="outline" size="sm" nativeButton={false} render={<a href="/" />}>{t.openApp}</Button> : <Button variant="outline" size="sm" onClick={onSignIn}>{t.signIn}</Button>}
      </header>
      <main className="scrollbar-gutter-both min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-8 px-4 py-6">
          <ErrorText error={error} />
          {!messages && !error && <Spinner className="mx-auto size-6" />}
          {messages?.map((m, i) => (
            <div key={m.id} className="flex flex-col gap-2">
              <MessageView lang={lang} message={m} index={i} live={false} idle={false} last by={about!.by ?? t.question} sources={m.role === 'assistant' ? sources : NONE} />
              {known && <Comments link={link} message={m.id!} list={comments.filter((c) => c.message === m.id)} onChange={loadComments} />}
            </div>
          ))}
        </div>
      </main>
    </div>
  )
}
const NONE = new Map<number, never>()

function Comments({ link, message, list, onChange }: { link: string; message: number; list: Comment[]; onChange: () => Promise<void> }) {
  const [writing, setWriting] = useState(false)
  const [text, setText] = useState('')
  const [remove, setRemove] = useState<Comment>()
  const work = useWork()
  const send = work.submit(async () => {
    await call('POST', `shared/${link}/comments`, { message, text })
    setText('')
    setWriting(false)
    await onChange()
  })
  return (
    <div className="flex flex-col gap-3">
      {list.length > 0 && (
        <ul aria-label={t.commentsTitle} className="flex flex-col gap-3 border-s-2 ps-4">
          {list.map((c) => (
            <li key={c.id} className="flex items-start gap-2.5 text-sm">
              <Avatar className="size-6"><AvatarFallback className="text-xs">{c.by[0]!.toUpperCase()}</AvatarFallback></Avatar>
              <div className="min-w-0 flex-1">
                <p className="flex flex-wrap items-baseline gap-x-2"><bdi className="truncate font-medium">{c.by}</bdi><time className="text-xs text-muted-foreground" dateTime={new Date(c.at * 1000).toISOString()}>{new Intl.DateTimeFormat(lang, { dateStyle: 'medium', timeStyle: 'short' }).format(c.at * 1000)}</time></p>
                <p dir="auto" className="wrap-anywhere whitespace-pre-wrap">{c.text}</p>
              </div>
              {c.can_delete && <IconButton label={t.removeComment} onClick={() => setRemove(c)}><Trash2Icon /></IconButton>}
            </li>
          ))}
        </ul>
      )}
      {writing ? (
        <form onSubmit={send} className="flex flex-col gap-3">
          <AreaField label={t.comment} required autoFocus rows={2} maxLength={1900} value={text} onChange={(e) => setText(e.target.value)} />
          <Submit work={work} label={t.addComment}><Button type="button" variant="ghost" onClick={() => { setWriting(false); work.setError(undefined) }}>{t.cancel}</Button></Submit>
        </form>
      ) : <Button variant="ghost" size="xs" className="self-start text-muted-foreground" onClick={() => setWriting(true)}><MessageSquarePlusIcon data-icon="inline-start" />{t.comment}</Button>}
      {remove && <Sure open onOpenChange={(o) => { if (!o) setRemove(undefined) }} title={t.removeCommentSure} onDo={async () => { await call('DELETE', `shared/${link}/comments/${remove.id}`); await onChange() }} />}
    </div>
  )
}
