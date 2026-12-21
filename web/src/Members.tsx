import { LogOutIcon, PlusIcon, UserIcon, UsersIcon, XIcon } from 'lucide-react'
import { useCallback, useEffect, useState } from 'react'
import { call, EVERYONE, type Member, type Project, type User, type WholeProject } from './api'
import { Button } from './components/ui/button'
import { Card, CardAction, CardContent, CardHeader, CardTitle } from './components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './components/ui/dialog'
import { FieldGroup } from './components/ui/field'
import { Item, ItemActions, ItemContent, ItemGroup, ItemMedia, ItemTitle } from './components/ui/item'
import { ErrorText } from './ErrorText'
import { Pick, PickField, Submit, Sure, TextField, useWork } from './forms'
import { t } from './i18n'
import { IconButton } from './IconButton'

type Group = { id: number; name: string }
type Everyone = { people: Member[]; groups: Member[]; /** Groups that the owner is in. */ offer: Group[] }
const nameOf = (g: Group) => (g.id === EVERYONE ? t.everyone : g.name)
const rights = () => [{ value: false, label: t.canUse }, { value: true, label: t.mayChange }]

/** Who works in a project. Only its owner decides about that, and others can leave. */
export function Members({ project, whole, user, onChanged, onLeft }: { project: Project; whole: WholeProject; user: User; onChanged: () => Promise<unknown>; onLeft: () => void }) {
  const [all, setAll] = useState<Everyone>()
  const [error, setError] = useState<unknown>()
  const [adding, setAdding] = useState(false)
  const [leaving, setLeaving] = useState(false)
  const path = `projects/${project.id}/people`
  const load = useCallback(() => call<Everyone>('GET', path).then((a) => { setAll(a); setError(undefined) }, setError), [path])
  useEffect(() => { if (whole.mine) void load() }, [load, whole.mine])
  const change = (work: Promise<unknown>) => void work.then(() => Promise.all([load(), onChanged()]), setError)

  if (!whole.mine) return (
    <Card size="sm">
      <CardHeader><CardTitle role="heading" aria-level={3}>{t.members}</CardTitle></CardHeader>
      <CardContent className="flex flex-col items-start gap-3 text-sm text-muted-foreground">
        <p className="wrap-anywhere">{t.belongsTo.replace('{who}', () => project.owner ?? '')} {whole.changes ? t.youMayChange : t.youMayUse}</p>
        <p>{t.ownChats}</p>
        <Button size="sm" variant="outline" onClick={() => setLeaving(true)}><LogOutIcon data-icon="inline-start" className="rtl:rotate-180" />{t.leave}</Button>
        {leaving && <Leave project={project} onClose={() => setLeaving(false)} onLeft={onLeft} />}
      </CardContent>
    </Card>
  )
  const list = [...(all?.groups ?? []).map((m) => ({ m, name: nameOf(m), key: 'g' + m.id, body: { group: m.id } })), ...(all?.people ?? []).map((m) => ({ m, name: m.name, key: 'u' + m.id, body: { email: m.name } }))]
  if (!user.share && !list.length) return null
  return (
    <Card size="sm">
      <CardHeader>
        <CardTitle role="heading" aria-level={3}>{t.members}</CardTitle>
        {user.share && <CardAction><IconButton label={t.shareProject} onClick={() => setAdding(true)}><PlusIcon /></IconButton></CardAction>}
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {list.length > 0 && (
          <ItemGroup aria-label={t.members} className="gap-1.5">
            {list.map(({ m, name, key, body }) => (
              <Item key={key} role="listitem" variant="muted" size="xs">
                <ItemMedia variant="icon">{key[0] === 'g' ? <UsersIcon /> : <UserIcon />}</ItemMedia>
                <ItemContent className="min-w-0"><ItemTitle className="w-full"><bdi className="truncate" title={name}>{name}</bdi></ItemTitle></ItemContent>
                <ItemActions className="gap-0">
                  <Pick<boolean> size="sm" aria-label={`${t.rights}: ${name}`} value={m.changes} items={rights()} disabled={!user.share} onChange={(changes) => change(call('POST', path, { ...body, changes }))} />
                  <IconButton label={`${t.remove}: ${name}`} onClick={() => change(call('DELETE', `${path}/${key}`))}><XIcon /></IconButton>
                </ItemActions>
              </Item>
            ))}
          </ItemGroup>
        )}
        <p className="text-sm text-muted-foreground">{list.length ? t.ownChats : t.membersHint}</p>
        <ErrorText error={error} />
      </CardContent>
      {adding && <Invite path={path} offer={(all?.offer ?? []).filter((g) => !all?.groups.some((m) => m.id === g.id))} onClose={() => setAdding(false)} onDone={() => { setAdding(false); change(Promise.resolve()) }} />}
    </Card>
  )
}

function Invite({ path, offer, onClose, onDone }: { path: string; offer: Group[]; onClose: () => void; onDone: () => void }) {
  const [group, setGroup] = useState<number | null>(null)
  const [email, setEmail] = useState('')
  const [changes, setChanges] = useState(false)
  const work = useWork()
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto sm:max-w-lg">
        <DialogHeader><DialogTitle>{t.shareProject}</DialogTitle><DialogDescription>{t.shareProjectHint}</DialogDescription></DialogHeader>
        <form onSubmit={work.submit(async () => { await call('POST', path, group === null ? { email, changes } : { group, changes }); onDone() })}>
          <FieldGroup>
            {offer.length > 0 && <PickField<number | null> label={t.shareWith} value={group} onChange={setGroup} items={[{ value: null, label: t.onePerson }, ...offer.map((g) => ({ value: g.id, label: nameOf(g) }))]} />}
            {group === null && <TextField label={t.email} hint={t.personHint} type="email" dir="ltr" autoComplete="off" required autoFocus value={email} onChange={(e) => setEmail(e.target.value)} />}
            <PickField<boolean> label={t.rights} hint={changes ? t.mayChangeHint : undefined} value={changes} onChange={setChanges} items={rights()} />
            <Submit work={work} label={t.share} />
          </FieldGroup>
        </form>
      </DialogContent>
    </Dialog>
  )
}

/** Asks before leaving a project of someone else. */
export function Leave({ project, onClose, onLeft }: { project: Project; onClose: () => void; onLeft: () => void }) {
  return <Sure open onOpenChange={(o) => { if (!o) onClose() }} title={t.leaveSure.replace('{name}', () => project.name)} hint={t.leaveHint.replace('{who}', () => project.owner ?? '')} label={t.leave}
    onDo={async () => { await call('DELETE', `projects/${project.id}/people/me`); onLeft() }} />
}
