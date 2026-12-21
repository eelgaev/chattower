import { EllipsisVerticalIcon, GitBranchIcon, KeyRoundIcon, PlusIcon, RefreshCwIcon, TagIcon, Trash2Icon } from 'lucide-react'
import { Fragment, useCallback, useEffect, useRef, useState } from 'react'
import { ApiError, call, type Repo, type User } from './api'
import { Button } from './components/ui/button'
import { Card, CardAction, CardContent, CardHeader, CardTitle } from './components/ui/card'
import { Combobox, ComboboxContent, ComboboxEmpty, ComboboxInput, ComboboxItem, ComboboxList, ComboboxTrigger } from './components/ui/combobox'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './components/ui/dialog'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from './components/ui/dropdown-menu'
import { FieldGroup } from './components/ui/field'
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemMedia, ItemTitle } from './components/ui/item'
import { Spinner } from './components/ui/spinner'
import { ErrorText, textOfError } from './ErrorText'
import { sizeText } from './files'
import { AreaField, Submit, Sure, sureOf, TextField, useWork } from './forms'
import { lang, t } from './i18n'
import { IconButton } from './IconButton'

const short = (ref: string) => ref.replace(/^refs\/(heads|tags)\//, '')
const isTag = (ref: string) => ref.startsWith('refs/tags/')

function ago(at: number): string {
  const s = Math.round(at - Date.now() / 1000)
  const [n, unit] = s > -60 ? [0, 'minute'] as const : s > -3600 ? [s / 60, 'minute'] as const : s > -86400 ? [s / 3600, 'hour'] as const : [s / 86400, 'day'] as const
  return new Intl.RelativeTimeFormat(lang, { numeric: 'auto' }).format(Math.round(n), unit)
}

/** The git repositories of a project, and where each of them is. All chats of the project see the same. */
export function Repos({ project, user, changes, onGit }: { project: number; user: User; /** The user may change the project. */ changes: boolean; onGit: () => void }) {
  const [repos, setRepos] = useState<Repo[]>()
  const [error, setError] = useState<unknown>()
  const [adding, setAdding] = useState(false)
  const [stayed, setStayed] = useState<string[]>([])
  const path = `projects/${project}`
  const load = useCallback(() => call<Repo[]>('GET', `${path}/repos`).then((r) => { setRepos(r); setError(undefined) }, setError), [path])
  useEffect(() => { if (user.git) void load() }, [load, user.git])
  const busy = !!repos?.some((r) => r.loading !== undefined)
  useEffect(() => {
    if (!busy) return
    const timer = setInterval(() => void load(), 1000)
    return () => clearInterval(timer)
  }, [busy, load])

  if (!user.git && !user.admin || !changes && !repos?.length) return null
  const go = async (to?: string, repo?: string) => {
    setStayed([])
    try {
      const { stay } = await call<{ stay: string[] }>('POST', `${path}/switch`, { to, repo })
      if (to) setStayed(stay)
      await load()
    } catch (e) { setError(e) }
  }
  const places = new Set(repos?.map((r) => r.at).filter(Boolean))
  const all = places.size > 1 ? t.differing : short([...places][0] ?? '')
  return (
    <Card size="sm" className="@2xl:col-span-2">
      <CardHeader>
        <CardTitle role="heading" aria-level={3}>{t.git}</CardTitle>
        {user.git && changes && (
          <CardAction className="flex items-center gap-1">
            {repos && repos.length > 1 && <>
              <RefPicker path={path} label={t.branchAll} at={places.size === 1 ? [...places][0]! : ''} shown={all} disabled={busy} onPick={(to) => void go(to)} />
              <IconButton label={t.updateAll} disabled={busy} onClick={() => void go()}><RefreshCwIcon /></IconButton>
            </>}
            <IconButton label={t.addRepo} onClick={() => setAdding(true)}><PlusIcon /></IconButton>
          </CardAction>
        )}
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {!user.git ? <><p className="text-sm text-muted-foreground">{t.gitOff}</p><Button size="sm" variant="outline" className="self-start" onClick={onGit}>{t.gitSwitchOn}</Button></>
          : repos && !repos.length && <p className="text-sm text-muted-foreground">{t.reposHint}</p>}
        {!!repos?.length && (
          <ItemGroup aria-label={t.git} className="gap-1.5">
            {repos.map((r) => <One key={r.id} repo={r} path={path} changes={changes} onGo={(to) => void go(to, r.id)} onChanged={load} />)}
          </ItemGroup>
        )}
        {stayed.length > 0 && <p role="status" dir="auto" className="text-sm text-muted-foreground">{t.stayed.replace('{names}', () => stayed.join(', '))}</p>}
        <ErrorText error={error} />
      </CardContent>
      {adding && <AddRepos path={path} onClose={() => setAdding(false)} onAdded={load} />}
    </Card>
  )
}

function One({ repo: r, path, changes, onGo, onChanged }: { repo: Repo; path: string; changes: boolean; onGo: (to?: string) => void; onChanged: () => Promise<unknown> }) {
  const [remove, setRemove] = useState(false)
  const [key, setKey] = useState(false)
  const busy = r.loading !== undefined
  // The code of an error, then what the server or git said about it.
  const [code, ...detail] = r.error.split(' ')
  const about = busy ? [r.loading ? t.repoLoading.replace('{n}', sizeText(r.loading)) : t.repoWaiting]
    : [r.head.slice(0, 8), r.synced > 0 && t.repoUpdated.replace('{t}', ago(r.synced)), r.size > 0 && sizeText(r.size)].filter((x) => x !== false && x !== '')
  return (
    <Item role="listitem" variant="muted" size="xs" className="flex-wrap sm:flex-nowrap">
      <ItemMedia variant="icon">{busy ? <Spinner /> : <GitBranchIcon />}</ItemMedia>
      <ItemContent className="min-w-0">
        <ItemTitle className="w-full"><bdi className="truncate" title={r.url}>{r.name}</bdi></ItemTitle>
        <ItemDescription role={busy ? 'status' : undefined}>{about.map((x, i) => <Fragment key={i}>{i > 0 && ' · '}<bdi>{x}</bdi></Fragment>)}</ItemDescription>
        {r.error && !busy && <ItemDescription role="alert" className="line-clamp-none wrap-anywhere text-destructive" title={detail.join(' ')}>{textOfError(new ApiError(code!))}</ItemDescription>}
      </ItemContent>
      {!changes ? r.at && <span className="flex max-w-56 items-center gap-1.5 px-2 text-sm text-muted-foreground [&>svg]:size-4">{isTag(r.at) ? <TagIcon /> : <GitBranchIcon />}<bdi className="truncate">{short(r.at)}</bdi></span> : <ItemActions className="max-w-full gap-0">
        {r.at && <RefPicker path={path} repo={r.id} label={t.branchOf.replace('{name}', () => r.name)} at={r.at} shown={short(r.at)} disabled={busy} onPick={onGo} />}
        <IconButton label={`${t.repoUpdate}: ${r.name}`} disabled={busy} onClick={() => onGo()}><RefreshCwIcon /></IconButton>
        <DropdownMenu>
          <DropdownMenuTrigger render={<Button size="icon-sm" variant="ghost" aria-label={`${t.options}: ${r.name}`} />}><EllipsisVerticalIcon /></DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-auto">
            <DropdownMenuItem onClick={() => setKey(true)}><KeyRoundIcon />{t.repoNewToken}</DropdownMenuItem>
            <DropdownMenuItem variant="destructive" onClick={() => setRemove(true)}><Trash2Icon />{t.remove}</DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </ItemActions>}
      {remove && <Sure open onOpenChange={setRemove} title={sureOf(r.name)} onDo={async () => { await call('DELETE', `${path}/repos/${r.id}`); await onChanged() }} />}
      {key && <NewToken repo={r} path={path} onClose={() => setKey(false)} onSaved={onChanged} />}
    </Item>
  )
}

type Ref = { name: string; count: number }
/** Picks a branch or tag of one repository, or of all. The server searches, as there can be thousands. */
function RefPicker({ path, repo, label, at, shown, disabled, onPick }: { path: string; repo?: string; label: string; at: string; shown: string; disabled: boolean; onPick: (to: string) => void }) {
  const [open, setOpen] = useState(false)
  const [words, setWords] = useState('')
  const [found, setFound] = useState<{ refs: Ref[]; more: boolean; of: number }>()
  const anchor = useRef<HTMLButtonElement>(null)
  useEffect(() => {
    if (!open) return
    const stop = new AbortController()
    const timer = setTimeout(() => call<typeof found>('GET', `${path}/refs?q=${encodeURIComponent(words)}${repo ? `&repo=${repo}` : ''}`, undefined, stop.signal).then(setFound, () => {}), words ? 200 : 0)
    return () => { clearTimeout(timer); stop.abort() }
  }, [open, words, path, repo])
  return (
    <Combobox<Ref> items={found?.refs ?? []} filter={null} open={open} onOpenChange={(o) => { setOpen(o); if (!o) { setWords(''); setFound(undefined) } }} inputValue={words} onInputValueChange={setWords}
      value={at ? { name: at, count: 0 } : null} isItemEqualToValue={(a, b) => a.name === b.name} itemToStringLabel={(r) => short(r.name)} onValueChange={(r) => { if (r && r.name !== at) onPick(r.name) }}>
      <ComboboxTrigger ref={anchor} disabled={disabled} aria-label={`${label}: ${shown}`} render={<Button size="sm" variant="ghost" className="max-w-56 min-w-0 shrink" />}>
        {isTag(at) ? <TagIcon /> : <GitBranchIcon />}<bdi className="truncate">{shown}</bdi>
      </ComboboxTrigger>
      <ComboboxContent align="end" className="w-72">
        <ComboboxInput showTrigger={false} aria-label={t.branchSearch} placeholder={t.branchSearch} />
        <ComboboxEmpty>{found ? t.branchNone : <Spinner />}</ComboboxEmpty>
        <ComboboxList>
          {(r: Ref) => (
            <ComboboxItem key={r.name} value={r}>
              {isTag(r.name) ? <TagIcon aria-label={t.tag} /> : <GitBranchIcon />}<bdi className="truncate">{short(r.name)}</bdi>
              {!repo && <span className="ms-auto shrink-0 text-xs text-muted-foreground">{t.branchCount.replace('{n}', String(r.count)).replace('{of}', String(found?.of ?? 0))}</span>}
            </ComboboxItem>
          )}
        </ComboboxList>
        {found?.more && <p className="border-t px-3 py-2 text-xs text-muted-foreground">{t.branchMore}</p>}
      </ComboboxContent>
    </Combobox>
  )
}

function AddRepos({ path, onClose, onAdded }: { path: string; onClose: () => void; onAdded: () => Promise<unknown> }) {
  const [urls, setUrls] = useState('')
  const [token, setToken] = useState('')
  const [user, setUser] = useState('')
  const work = useWork()
  const add = work.submit(async () => {
    let left = [...new Set(urls.split(/\s+/).filter(Boolean))]
    // Those that were added are gone from the list, if a later one is wrong.
    try { while (left.length) { await call('POST', `${path}/repos`, { url: left[0], token, user }); left = left.slice(1) } } finally { setUrls(left.join('\n')); await onAdded() }
    onClose()
  })
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto sm:max-w-lg">
        <DialogHeader><DialogTitle>{t.addRepo}</DialogTitle><DialogDescription>{t.reposHint}</DialogDescription></DialogHeader>
        <form onSubmit={add}>
          <FieldGroup>
            <AreaField label={t.repoUrls} hint={t.repoUrlsHint} dir="ltr" rows={4} required autoFocus spellCheck={false} value={urls} onChange={(e) => setUrls(e.target.value)} />
            <TextField label={t.repoToken} hint={t.repoTokenHint} dir="ltr" type="password" autoComplete="off" value={token} onChange={(e) => setToken(e.target.value)} />
            {token && <TextField label={t.repoUser} dir="ltr" autoComplete="off" value={user} onChange={(e) => setUser(e.target.value)} />}
            <Submit work={work} label={t.addRepo} />
          </FieldGroup>
        </form>
      </DialogContent>
    </Dialog>
  )
}

function NewToken({ repo, path, onClose, onSaved }: { repo: Repo; path: string; onClose: () => void; onSaved: () => Promise<unknown> }) {
  const [token, setToken] = useState('')
  const [user, setUser] = useState('')
  const work = useWork()
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader><DialogTitle>{t.repoNewToken}</DialogTitle><DialogDescription dir="ltr" className="wrap-anywhere">{repo.url}</DialogDescription></DialogHeader>
        <form onSubmit={work.submit(async () => { await call('POST', `${path}/repos/${repo.id}`, { token, user }); await onSaved(); onClose() })}>
          <FieldGroup>
            <TextField label={t.repoToken} hint={t.repoTokenHint} dir="ltr" type="password" autoComplete="off" autoFocus value={token} onChange={(e) => setToken(e.target.value)} />
            <TextField label={t.repoUser} dir="ltr" autoComplete="off" value={user} onChange={(e) => setUser(e.target.value)} />
            <Submit work={work} label={t.save} />
          </FieldGroup>
        </form>
      </DialogContent>
    </Dialog>
  )
}
