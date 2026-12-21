import { CalendarIcon, MonitorDownIcon, ChevronsUpDownIcon, DownloadIcon, EllipsisIcon, FolderIcon, FolderOpenIcon, FolderPlusIcon, ListTodoIcon, LogOutIcon, PencilIcon, PlusIcon, SearchIcon, SettingsIcon, ShieldIcon, SquarePenIcon, Trash2Icon, UsersIcon, XIcon } from 'lucide-react'
import { useEffect, useState, type DragEvent, type HTMLAttributes } from 'react'
import { call, type Chat, type Project, type Hit, type User } from './api'
import { Avatar, AvatarFallback } from './components/ui/avatar'
import { Button } from './components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from './components/ui/collapsible'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './components/ui/dialog'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuSub, DropdownMenuSubContent, DropdownMenuSubTrigger, DropdownMenuTrigger } from './components/ui/dropdown-menu'
import { FieldGroup } from './components/ui/field'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from './components/ui/input-group'
import { Sidebar, SidebarContent, SidebarFooter, SidebarGroup, SidebarGroupAction, SidebarGroupContent, SidebarGroupLabel, SidebarHeader, SidebarMenu, SidebarMenuAction, SidebarMenuButton, SidebarMenuItem, useSidebar } from './components/ui/sidebar'
import { ErrorText } from './ErrorText'
import { useInstall } from './install'
import { exportChat, type Format } from './export'
import { PickField, Submit, Sure, sureOf, TextField, useWork } from './forms'
import { lang, t } from './i18n'
import { Logo } from './Logo'
import { Leave } from './Members'
import { cn } from 'cn'

/** A chat that is dragged, so that nothing else takes it. */
const CHAT = 'application/x-chattower-chat'

/** Takes chats that are dropped here. */
function useDrop(onChat: (id: number) => void): [over: boolean, HTMLAttributes<HTMLElement>] {
  const [over, setOver] = useState(false)
  const can = (e: DragEvent) => e.dataTransfer.types.includes(CHAT)
  return [over, {
    onDragOver: (e) => { if (can(e)) { e.preventDefault(); e.dataTransfer.dropEffect = 'move'; setOver(true) } },
    onDragLeave: (e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(false) },
    onDrop: (e) => { setOver(false); if (can(e)) { e.preventDefault(); onChat(Number(e.dataTransfer.getData(CHAT))) } },
  }]
}
const OVER = 'rounded-lg bg-sidebar-accent ring-2 ring-sidebar-ring'

/** Which chat is open. `project` is where a new one goes. */
export type Place = { id: number | null; project: number | null; chat?: Chat }
type Thing = { chat: Chat } | { project: Project | null }

type Props = {
  user: User; chats: Chat[]; projects: Project[]; more: boolean; error: unknown
  /** `null` is a new chat, and `undefined` is none. */
  open: number | null | undefined
  /** The project that is open, or that the open chat belongs to. */
  inside: number | null
  onGo: (id: number | null, project?: number | null) => void
  /** Something else than a chat is open. */
  page?: 'tasks' | 'calendar'
  onPage: (page: 'tasks' | 'calendar') => void
  onMore: () => void; onSettings: () => void; /** Opens the admin page. */ onAdmin: () => void; onSignOut: () => void; onError: (e: unknown) => void
  /** Something was renamed, moved or deleted. */
  onChanged: (removedChat?: number) => void
}

export function Chats({ user, chats, projects, more, error, open, inside, page, onGo, onPage, onMore, onSettings, onAdmin, onSignOut, onError, onChanged }: Props) {
  const install = useInstall()
  const { setOpenMobile } = useSidebar()
  const [words, setWords] = useState('')
  const [hits, setHits] = useState<Hit[]>()
  const [change, setChange] = useState<Thing>()
  const [remove, setRemove] = useState<Thing>()
  useEffect(() => {
    if (!words.trim()) return setHits(undefined)
    // An older search is cancelled, so that the server stops it too: through a long history, it can take seconds.
    const stop = new AbortController()
    const timer = setTimeout(() => void call<Hit[]>('GET', 'search?q=' + encodeURIComponent(words), undefined, stop.signal).then((h) => { if (!stop.signal.aborted) setHits(h) }, (e) => { if (!stop.signal.aborted) onError(e) }), 250)
    return () => { stop.abort(); clearTimeout(timer) }
  }, [words, onError])
  const go = (id: number | null, project?: number | null) => { setOpenMobile(false); onGo(id, project) }
  const [leave, setLeave] = useState<Project>()
  const move = (chat: number, project: number | null) => {
    const c = chats.find((c) => c.id === chat)
    if (c && c.project_id !== project) call('POST', `chats/${chat}`, { project_id: project }).then(() => onChanged(), onError)
  }
  const [over, drop] = useDrop((chat) => move(chat, null))

  const row = (c: Chat) => (
    <SidebarMenuItem key={c.id}>
      <SidebarMenuButton isActive={c.id === open} aria-current={c.id === open ? 'page' : undefined} onClick={(e) => { if (!e.ctrlKey && !e.metaKey && !e.shiftKey) { e.preventDefault(); go(c.id) } }}
        // A link, because Firefox doesn't drag buttons, and to open it in another tab.
        render={<a href={`#chat/${c.id}`} onDragStart={(e) => { e.dataTransfer.clearData(); e.dataTransfer.setData(CHAT, String(c.id)); e.dataTransfer.effectAllowed = 'move' }} />}><bdi className="truncate">{c.title || t.untitled}</bdi></SidebarMenuButton>
      <Actions name={c.title || t.untitled} onExport={(f) => void exportChat(c, f).catch(onError)} onChange={() => setChange({ chat: c })} onRemove={() => setRemove({ chat: c })} />
    </SidebarMenuItem>
  )
  const loose = chats.filter((c) => !projects.some((p) => p.id === c.project_id))
  return (
    <Sidebar side={lang === 'he' ? 'right' : 'left'}>
      <SidebarHeader>
        <div className="flex h-8 items-center gap-2 px-2 font-semibold"><Logo className="size-6" /><bdi>ChatTower</bdi></div>
        <SidebarMenu>
          <SidebarMenuItem><SidebarMenuButton isActive={open === null && inside === null} onClick={() => go(null)}><SquarePenIcon />{t.newChat}</SidebarMenuButton></SidebarMenuItem>
          {([['tasks', t.tasks, <ListTodoIcon />], ['calendar', t.calendar, <CalendarIcon />]] as const).map(([what, name, icon]) => (
            <SidebarMenuItem key={what}><SidebarMenuButton isActive={page === what} aria-current={page === what ? 'page' : undefined} onClick={() => { setOpenMobile(false); onPage(what) }}>{icon}{name}</SidebarMenuButton></SidebarMenuItem>
          ))}
        </SidebarMenu>
        <InputGroup className="bg-background">
          <InputGroupInput type="search" dir={words ? 'auto' : undefined} aria-label={t.search} placeholder={t.search} value={words} onChange={(e) => setWords(e.target.value)} />
          <InputGroupAddon><SearchIcon /></InputGroupAddon>
          {words && <InputGroupAddon align="inline-end"><InputGroupButton size="icon-xs" aria-label={t.clear} title={t.clear} onClick={() => setWords('')}><XIcon /></InputGroupButton></InputGroupAddon>}
        </InputGroup>
      </SidebarHeader>
      <SidebarContent>
        {hits ? (
          <SidebarGroup>
            {hits.length ? (
              <SidebarMenu>
                {hits.map((h) => (
                  <SidebarMenuItem key={h.chat_id}>
                    <SidebarMenuButton size="lg" isActive={h.chat_id === open} onClick={() => go(h.chat_id)}>
                      <span className="flex min-w-0 flex-col">
                        <bdi className="truncate text-start">{h.title || t.untitled}</bdi>
                        <bdi className="truncate text-start text-xs text-muted-foreground">{h.text}</bdi>
                      </span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                ))}
              </SidebarMenu>
            ) : <p role="status" className="px-2 text-sm text-muted-foreground">{t.noHits}</p>}
          </SidebarGroup>
        ) : (
          <>
            <SidebarGroup>
              <SidebarGroupLabel>{t.projects}</SidebarGroupLabel>
              {projects.length > 0 && <SidebarGroupAction aria-label={t.newProject} title={t.newProject} onClick={() => setChange({ project: null })}><PlusIcon /></SidebarGroupAction>}
              <SidebarGroupContent>
                <SidebarMenu>
                  {projects.map((p) => (
                    <Shelf key={p.id} project={p} onChat={(chat) => move(chat, p.id)} inside={inside === p.id} open={open === null && inside === p.id} onOpen={() => go(null, p.id)}
                      actions={p.owner === null ? <Actions name={p.name} onChange={() => setChange({ project: p })} onRemove={() => setRemove({ project: p })} /> : <Actions name={p.name} onLeave={() => setLeave(p)} />}>
                      {chats.filter((c) => c.project_id === p.id).map(row)}
                    </Shelf>
                  ))}
                  {!projects.length && <SidebarMenuItem><SidebarMenuButton onClick={() => setChange({ project: null })}><FolderPlusIcon />{t.newProject}</SidebarMenuButton></SidebarMenuItem>}
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>
            <SidebarGroup {...drop} className={cn(over && OVER)}>
              <SidebarGroupLabel>{t.chats}</SidebarGroupLabel>
              <SidebarGroupContent>
                {chats.length ? <SidebarMenu>{loose.map(row)}</SidebarMenu> : <p className="px-2 text-sm text-muted-foreground">{t.noChats}</p>}
                {more && <Button variant="ghost" size="sm" className="mt-1 w-full" onClick={onMore}>{t.more}</Button>}
              </SidebarGroupContent>
            </SidebarGroup>
          </>
        )}
      </SidebarContent>
      <SidebarFooter>
        <ErrorText error={error} />
        <InstallCard />
        <SidebarMenu>
          <SidebarMenuItem>
            <DropdownMenu>
              <DropdownMenuTrigger render={<SidebarMenuButton size="lg" aria-label={`${t.account}: ${user.email}`} />}>
                <Avatar className="size-7"><AvatarFallback>{user.email[0]!.toUpperCase()}</AvatarFallback></Avatar>
                <bdi className="min-w-0 flex-1 truncate text-start">{user.email}</bdi>
                <ChevronsUpDownIcon />
              </DropdownMenuTrigger>
              <DropdownMenuContent side="top" align="start">
                <DropdownMenuGroup>
                  <DropdownMenuItem onClick={() => { setOpenMobile(false); onSettings() }}><SettingsIcon />{t.settings}</DropdownMenuItem>
                  {user.admin && <DropdownMenuItem onClick={() => { setOpenMobile(false); onAdmin() }}><ShieldIcon />{t.administration}</DropdownMenuItem>}
                  {install.how === 'button' && <DropdownMenuItem onClick={install.install}><MonitorDownIcon />{t.installApp}</DropdownMenuItem>}
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onClick={onSignOut}><LogOutIcon className="rtl:rotate-180" />{t.signOut}</DropdownMenuItem>
                </DropdownMenuGroup>
              </DropdownMenuContent>
            </DropdownMenu>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarFooter>
      {change && <Change thing={change} projects={projects} onClose={() => setChange(undefined)} onDone={(made) => { setChange(undefined); onChanged(); if (made !== undefined) go(null, made) }} />}
      {leave && <Leave project={leave} onClose={() => setLeave(undefined)} onLeft={() => { onChanged(); if (open === null && inside === leave.id) go(null) }} />}
      {remove && <Remove thing={remove} onClose={() => setRemove(undefined)} onDone={(chat, project) => { onChanged(chat); if (project !== undefined && open === null && inside === project) go(null) }} />}
    </Sidebar>
  )
}

/** A project with its chats. It unfolds by itself when it or one of its chats is open. A click opens its page, and another one folds it. */
function Shelf({ project, inside, open: here, onOpen, onChat, actions, children }: { project: Project; /** A chat was dropped on it. */ onChat: (id: number) => void; inside: boolean; open: boolean; onOpen: () => void; actions: React.ReactNode; children: React.ReactNode[] }) {
  const [open, setOpen] = useState(inside)
  useEffect(() => { if (inside) setOpen(true) }, [inside])
  const [over, drop] = useDrop((chat) => { setOpen(true); onChat(chat) })
  return (
    <Collapsible open={open} onOpenChange={(o) => { setOpen(here ? o : true); if (!here) onOpen() }} render={<SidebarMenuItem {...drop} className={cn(over && OVER)} />}>
      <CollapsibleTrigger render={<SidebarMenuButton isActive={here} aria-current={here ? 'page' : undefined} />}>{open ? <FolderOpenIcon /> : <FolderIcon />}<bdi className="truncate">{project.name}</bdi>{project.owner !== null && <UsersIcon className="text-muted-foreground" role="img" aria-label={t.sharedByWho.replace('{who}', () => project.owner!)}><title>{t.sharedByWho.replace('{who}', () => project.owner!)}</title></UsersIcon>}</CollapsibleTrigger>
      {actions}
      <CollapsibleContent>
        {children.length ? <SidebarMenu className="ms-3.5 w-auto border-s ps-2">{children}</SidebarMenu> : <p className="ms-3.5 border-s px-4 py-1.5 text-xs text-muted-foreground">{t.noneInside}</p>}
      </CollapsibleContent>
    </Collapsible>
  )
}

function Actions({ name, onExport, onChange, onRemove, onLeave }: { name: string; onExport?: (f: Format) => void; onChange?: () => void; onRemove?: () => void; onLeave?: () => void }) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={<SidebarMenuAction showOnHover className="pointer-coarse:opacity-100" aria-label={`${t.options}: ${name}`} />}><EllipsisIcon /></DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="min-w-40">
        <DropdownMenuGroup>
          {onChange && <DropdownMenuItem onClick={onChange}><PencilIcon />{t.change}</DropdownMenuItem>}
          {onExport && (
            <DropdownMenuSub>
              <DropdownMenuSubTrigger><DownloadIcon />{t.download}</DropdownMenuSubTrigger>
              <DropdownMenuSubContent>
                <DropdownMenuItem onClick={() => onExport('md')}>{t.asMarkdown}</DropdownMenuItem>
                <DropdownMenuItem onClick={() => onExport('txt')}>{t.asText}</DropdownMenuItem>
                <DropdownMenuItem onClick={() => onExport('json')}>{t.asJson}</DropdownMenuItem>
                <DropdownMenuItem onClick={() => onExport('png')}>{t.asPicture}</DropdownMenuItem>
              </DropdownMenuSubContent>
            </DropdownMenuSub>
          )}
          {onLeave && <DropdownMenuItem onClick={onLeave}><LogOutIcon className="rtl:rotate-180" />{t.leave}</DropdownMenuItem>}
          {onRemove && <DropdownMenuItem variant="destructive" onClick={onRemove}><Trash2Icon />{t.remove}</DropdownMenuItem>}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/** Renames and moves chats, and names projects. */
function Change({ thing, projects, onClose, onDone }: { thing: Thing; projects: Project[]; onClose: () => void; onDone: (made?: number) => void }) {
  const chat = 'chat' in thing ? thing.chat : undefined
  const project = 'project' in thing ? thing.project : undefined
  const [name, setName] = useState(chat?.title ?? project?.name ?? '')
  const [inside, setInside] = useState(chat?.project_id ?? null)
  const work = useWork()
  const save = work.submit(async () => {
    const { id } = await call<{ id?: number }>('POST', chat ? `chats/${chat.id}` : project ? `projects/${project.id}` : 'projects', chat ? { title: name, project_id: inside } : { name })
    onDone(chat || project ? undefined : id)
  })
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent>
        <DialogHeader><DialogTitle>{chat || project ? t.change : t.newProject}</DialogTitle>{!chat && !project && <DialogDescription>{t.newProjectHint}</DialogDescription>}</DialogHeader>
        <form onSubmit={save}>
          <FieldGroup>
            <TextField label={t.name} dir="auto" required maxLength={100} autoFocus value={name} onChange={(e) => setName(e.target.value)} />
            {chat && projects.length > 0 && (
              <PickField<number | null> label={t.project} value={inside} onChange={setInside} items={[{ value: null, label: t.noProject }, ...projects.map((p) => ({ value: p.id, label: p.name }))]} />
            )}
            <Submit work={work} label={t.save} />
          </FieldGroup>
        </form>
      </DialogContent>
    </Dialog>
  )
}

function Remove({ thing, onClose, onDone }: { thing: Thing; onClose: () => void; onDone: (chat?: number, project?: number) => void }) {
  const chat = 'chat' in thing ? thing.chat : undefined
  const project = 'project' in thing ? thing.project : undefined
  const work = async () => {
    await call('DELETE', chat ? `chats/${chat.id}` : `projects/${project!.id}`)
    onDone(chat?.id, project?.id)
  }
  return <Sure open onOpenChange={(o) => { if (!o) onClose() }} title={sureOf(chat ? chat.title || t.untitled : project!.name)} hint={project ? t.projectHint : undefined} onDo={work} />
}

/** Suggests installing the page as an app, until it is put away. */
function InstallCard() {
  const install = useInstall()
  if (!install.how || install.hidden) return null
  return (
    <div className="relative mx-2 rounded-lg border bg-background p-3 text-sm shadow-xs">
      <button type="button" aria-label={t.notNow} onClick={install.hide} className="absolute end-1.5 top-1.5 rounded-sm p-1 text-muted-foreground hover:bg-muted hover:text-foreground"><XIcon className="size-3.5" /></button>
      <div className="flex items-center gap-2 pe-5 font-medium"><Logo className="size-5" />{t.installTitle}</div>
      <p className="mt-1 text-muted-foreground">{install.how === 'ios' ? t.installIos : install.how === 'mac' ? t.installMac : t.installText}</p>
      {install.how === 'button' && <Button size="sm" className="mt-2 w-full" onClick={install.install}><MonitorDownIcon />{t.installApp}</Button>}
    </div>
  )
}
