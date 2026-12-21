import { CSPProvider } from '@base-ui/react/csp-provider'
import { DirectionProvider } from '@base-ui/react/direction-provider'
import { FolderCodeIcon, FolderIcon, MessageCircleDashedIcon, XIcon } from 'lucide-react'
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from 'react'
import { ApiError, call, PAGE, type Chat, type Project, type Server, type Sso, type Status, type User } from './api'
import { Banners } from './Banners'
import { Calendar } from './Calendar'
import { Chats, type Place } from './Chats'
import { ChatView } from './ChatView'
import { Button } from './components/ui/button'
import { SidebarInset, SidebarProvider, SidebarTrigger } from './components/ui/sidebar'
import { Spinner } from './components/ui/spinner'
import { TooltipProvider } from './components/ui/tooltip'
import { ErrorText } from './ErrorText'
import { keyOf, reopen, useFolder } from './folder/workspace'
import { Split, useChatWidth } from './folder/Split'
import { useIsMobile } from './hooks/use-mobile'
import { lang, t } from './i18n'
import { IconButton } from './IconButton'
import { cn } from './lib/utils'
import { Admin, Settings, type AdminAt } from './Settings'
import { ShareButton } from './Share'
import { Confirmed, mailed, SignIn } from './SignIn'
import { cameBack } from './SignOn'
import { SharedPage } from './SharedPage'
import { Fill } from './Steps'
import { Tasks } from './Tasks'

const Workbench = lazy(() => import('./folder/Workbench'))

/** How signing in somewhere else went. */
const { problem, connected } = cameBack()
/** The secret part of a link to a shared chat. */
const link = /^\/share\/([0-9a-f]+)$/.exec(location.pathname)?.[1]

export function App() {
  const [status, setStatus] = useState<Status>()
  const [error, setError] = useState<unknown>()
  const [, redraw] = useState(0)
  const load = useCallback(() => void call<Status>('GET', 'status').then(setStatus, setError), [])
  useEffect(load, [load])
  const [signing, setSigning] = useState(false)
  // A link to choose a new password is followed even by who is signed in.
  const [resetting, setResetting] = useState(mailed.reset)
  const signedIn = useCallback(() => { setResetting(undefined); load() }, [load])
  const signIn = useCallback(() => setSigning(true), [])
  const onLanguage = () => redraw((n) => n + 1)
  return (
    <CSPProvider disableStyleElements>
      <DirectionProvider direction={lang === 'he' ? 'rtl' : 'ltr'}>
        <TooltipProvider>
          {!status ? <main className="grid min-h-svh place-items-center p-6">{error ? <ErrorText error={error} /> : <Spinner className="size-6" />}</main>
            : link && (status.user || !signing) ? <SharedPage link={link} user={status.user} onSignIn={signIn} />
            : !status.user || resetting ? <SignIn status={status} reset={resetting} problem={problem} onDone={signedIn} onLanguage={onLanguage} />
            : <SidebarProvider key={status.user.id} className="h-svh min-h-0"><Main user={status.user} services={status.sso} onUser={load} onLanguage={onLanguage} /></SidebarProvider>}
        </TooltipProvider>
      </DirectionProvider>
    </CSPProvider>
  )
}

function Main({ user, services, onUser, onLanguage }: { user: User; services: Sso[]; onUser: () => void; onLanguage: () => void }) {
  const [chats, setChats] = useState<Chat[]>([])
  const [more, setMore] = useState(false)
  const [projects, setProjects] = useState<Project[]>([])
  const [servers, setServers] = useState<Server[]>()
  const [open, setOpen] = useState<Place>({ id: null, project: null })
  // Changes only when the user picks another chat, so a chat created by its first message keeps its view.
  const [view, setView] = useState(0)
  const [page, setPage] = useState<'chat' | 'tasks' | 'calendar' | 'settings' | /** The settings, at the account. */ 'account' | 'admin' | /** The admin page, at one part. */ AdminAt>(connected ? 'account' : 'chat')
  const [temporary, setTemporary] = useState(false)
  const [error, setError] = useState<unknown>(() => problem && new ApiError(problem))

  const loadChats = useCallback(() => void call<Chat[]>('GET', 'chats').then((c) => { setChats(c); setMore(c.length === PAGE) }, setError), [])
  const loadMore = () => void call<Chat[]>('GET', `chats?skip=${chats.length}`).then((c) => {
    setChats((old) => [...old, ...c.filter((x) => !old.some((o) => o.id === x.id))])
    setMore(c.length === PAGE)
  }, setError)
  const loadProjects = useCallback(() => void call<Project[]>('GET', 'projects').then(setProjects, setError), [])
  const loadServers = useCallback(() => void call<Server[]>('GET', 'servers').then(setServers, setError), [])
  useEffect(() => { loadChats(); loadProjects(); loadServers() }, [loadChats, loadProjects, loadServers])

  // Models have to know what "tomorrow at 10" means for this user.
  useEffect(() => {
    const zone = Intl.DateTimeFormat().resolvedOptions().timeZone
    if (zone && zone !== user.zone) call('POST', 'zone', { zone }).catch(() => { /* A zone that the server doesn't know; it keeps the old one. */ })
  }, [user.zone])

  // A temporary chat is gone as soon as it is left, also by closing the page.
  const fleeting = temporary ? open.id : null
  const deleted = useRef<number>(null)
  useEffect(() => {
    if (fleeting === null) return
    const leave = () => { if (deleted.current !== fleeting) void fetch(`/api/chats/${fleeting}`, { method: 'DELETE', keepalive: true }).catch(() => {}) }
    addEventListener('pagehide', leave)
    return () => { removeEventListener('pagehide', leave); leave() }
  }, [fleeting])

  const go = async (id: number | null, project: number | null = null) => {
    setError(undefined)
    try {
      // A search can find chats that are too old to be in the list.
      const chat = id === null ? undefined : chats.find((c) => c.id === id) ?? await call<Chat>('GET', `chats/${id}`)
      // Opening the chat that is behind another page only closes that page, and its reply goes on.
      if (id === null || id !== open.id) { setOpen({ id, project, chat }); setView((v) => v + 1); setTemporary(false) }
      setPage('chat')
    } catch (e) {
      setError(e)
    }
  }
  const settings = page === 'settings' || page === 'account'
  const admin = page === 'admin' || page === 'servers' || page === 'files' || page === 'git' || page === 'tools'
  // The address says what is open, for bookmarks, the back button and loading the page again.
  const here = page === 'tasks' || page === 'calendar' ? '#' + page : settings ? '#settings' : admin ? '#admin' : open.id !== null ? (fleeting === null ? `#chat/${open.id}` : '') : open.project !== null ? `#project/${open.project}` : ''
  const visit = async (to: string) => {
    const [, what, n] = /^#(\w+)(?:\/(\d+))?$/.exec(to) ?? []
    if (what === 'tasks' || what === 'calendar' || what === 'settings') return setPage(what)
    if (what === 'admin') return setPage(user.admin ? 'admin' : 'chat')
    if (what === 'project' && n) {
      const all = await call<Project[]>('GET', 'projects').catch(() => [])
      return go(null, all.some((p) => p.id === Number(n)) ? Number(n) : null)
    }
    await go(what === 'chat' && n ? Number(n) : null)
  }
  const now = useRef({ here, visit })
  now.current = { here, visit }
  const following = useRef(false)
  // Goes up when an address was followed. If it couldn't be opened, it is corrected.
  const [moved, setMoved] = useState(0)
  useEffect(() => {
    const follow = () => {
      if (location.hash === now.current.here) return
      following.current = true
      void now.current.visit(location.hash).then(() => { following.current = false; setMoved((n) => n + 1) })
    }
    if (connected || problem) history.replaceState(null, '', now.current.here || location.pathname)
    else follow()
    addEventListener('popstate', follow)
    return () => removeEventListener('popstate', follow)
  }, [])
  const followed = useRef(0)
  useEffect(() => {
    const fixes = followed.current !== moved
    followed.current = moved
    if (following.current || here === location.hash) return
    if (fixes) history.replaceState(null, '', here || location.pathname)
    else history.pushState(null, '', here || location.pathname)
  }, [here, moved])
  const signOut = async () => {
    try {
      // Afterwards the server wouldn't let us any more.
      if (fleeting !== null) { await call('DELETE', `chats/${fleeting}`); deleted.current = fleeting }
      await call('POST', 'logout')
      history.replaceState(null, '', location.pathname)
      onUser()
    } catch (e) {
      setError(e)
    }
  }
  const chat = chats.find((c) => c.id === open.id) ?? (open.id === null ? undefined : open.chat)
  // A chat that was just created isn't in the list yet.
  const inside = chat ? chat.project_id : open.project
  const project = projects.find((p) => p.id === inside)
  // The folder on this computer that belongs to the project, with an editor next to the chat.
  const key = inside === null || inside === undefined ? undefined : keyOf(user.id, inside)
  const folder = useFolder(key)
  const phone = useIsMobile()
  // Phones have room for only one of them, and begin with the chat.
  const [chosen, setFiles] = useState<boolean>()
  const files = chosen ?? !phone
  const working = !!folder.space && files
  const [width, setWidth] = useChatWidth()
  return (
    <>
      <Chats user={user} chats={chats} projects={projects} open={page === 'chat' ? open.id : undefined} inside={inside} page={page === 'tasks' || page === 'calendar' ? page : undefined} more={more} error={error}
        onGo={(id, project) => void go(id, project)} onMore={loadMore} onError={setError} onPage={setPage} onSettings={() => setPage('settings')} onAdmin={() => setPage('admin')} onSignOut={() => void signOut()}
        onChanged={(removed) => { if (removed !== undefined && removed === open.id) void go(null); loadChats(); loadProjects() }} />
      <SidebarInset className="min-w-0 overflow-hidden">
        <header className="flex h-12 shrink-0 items-center gap-2 px-3">
          <SidebarTrigger />
          {page === 'chat' && project && open.id !== null && <><Button variant="ghost" size="sm" className="max-w-[40%] min-w-0 shrink-0 text-muted-foreground" onClick={() => void go(null, project.id)}><FolderIcon data-icon="inline-start" /><bdi className="truncate">{project.name}</bdi></Button><span aria-hidden="true" className="text-muted-foreground">/</span></>}
          <h1 className="min-w-0 flex-1 truncate text-sm font-medium"><bdi>{settings ? t.settings : admin ? t.administration : page === 'tasks' ? t.tasks : page === 'calendar' ? t.calendar : fleeting !== null ? t.temporary : chat?.title}</bdi></h1>
          {page === 'chat' && key && folder.before && !folder.space && <Button variant="outline" size="sm" className="max-w-[40%] min-w-0" onClick={() => void reopen(key).catch(setError)}><FolderCodeIcon data-icon="inline-start" /><span className="truncate"><Fill text={t.folderAgain}>{folder.before}</Fill></span></Button>}
          {page === 'chat' && folder.space && <IconButton label={files ? t.folderHide : t.folderShow} variant={files ? 'secondary' : 'ghost'} aria-pressed={files} onClick={() => setFiles(!files)}><FolderCodeIcon /></IconButton>}
          {page === 'chat' && open.id === null && <IconButton label={t.temporary} hint={t.temporaryHint} variant={temporary ? 'secondary' : 'ghost'} aria-pressed={temporary} onClick={() => setTemporary(!temporary)}><MessageCircleDashedIcon /></IconButton>}
          {page === 'chat' && open.id !== null && fleeting === null && user.share && <ShareButton key={open.id} chat={open.id} strangers={user.share === 'public'} />}
          {page !== 'chat' && <IconButton label={t.back} onClick={() => setPage('chat')}><XIcon /></IconButton>}
        </header>
        <Banners banners={user.banners} />
        <Confirmed />
        <div className="relative flex min-h-0 flex-1 flex-col">
          {page === 'tasks' && <Tasks />}
          {page === 'calendar' && <Calendar user={user} onServers={() => setPage('tools')} />}
          {admin && user.admin && <Admin key={page} at={page === 'admin' ? undefined : page} user={user} servers={servers ?? []} onServers={loadServers} onUser={onUser} />}
          {settings && <Settings key={page} at={page === 'account' ? 'account' : undefined} user={user} services={services} servers={servers ?? []} onServers={loadServers} onUser={onUser} onLanguage={onLanguage} onChats={loadChats} />}
          {servers && (
            // Stays there behind other pages, with its size, so that a reply isn't stopped, no half-written message is lost, and it doesn't scroll away.
            <div className={cn('flex min-h-0 flex-1', page !== 'chat' && 'invisible absolute inset-0')}>
              {working && (
                <div className={cn('flex min-w-0 flex-1', phone && 'absolute inset-0 z-10')}>
                  <Suspense fallback={<Spinner className="m-auto size-6" />}><Workbench key={key} id={key!} space={folder.space!} onAsked={() => { if (phone) setFiles(false) }} /></Suspense>
                </div>
              )}
              {working && !phone && <Split width={width} onWidth={setWidth} />}
              <div className={cn('flex min-h-0 min-w-0 flex-col', working && !phone ? 'shrink-0' : 'flex-1')} style={working && !phone ? { width } : undefined}>
              <ChatView key={`${view} ${servers.length > 0}`} chat={open.chat} id={open.id} project={open.project === null ? undefined : projects.find((p) => p.id === open.project)} bases={project?.bases} servers={servers} user={user} temporary={temporary} shown={page === 'chat'} space={folder.space}
                onCreated={(id) => setOpen((o) => ({ ...o, id }))} onChanged={loadChats} onProject={loadProjects} onAddServer={() => setPage(user.admin ? 'servers' : 'settings')} onStorage={() => setPage('files')} onGit={() => setPage('git')} />
              </div>
            </div>
          )}
        </div>
      </SidebarInset>
    </>
  )
}
