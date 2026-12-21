import { useCallback, useEffect, useState } from 'react'
import { call, EVERYONE, PAGE, type Account, type Base, type Group, type Server, type ToolServer } from './api'
import { Avatar, AvatarFallback } from './components/ui/avatar'
import { Badge } from './components/ui/badge'
import { Button } from './components/ui/button'
import { FieldGroup, FieldLegend, FieldSet } from './components/ui/field'
import { ErrorText } from './ErrorText'
import { Add, Choices, Delete, Row, Rows, Section, Submit, Sure, SwitchField, TextField, useWork } from './forms'
import { t } from './i18n'

export function Users({ me }: { me: number }) {
  const [users, setUsers] = useState<Account[]>([])
  const [more, setMore] = useState(false)
  const [groups, setGroups] = useState<Group[]>([])
  const [error, setError] = useState<unknown>()
  const load = useCallback((after = 0) => void call<Account[]>('GET', `users?after=${after}`).then((u) => {
    setUsers((old) => (after ? [...old, ...u] : u))
    setMore(u.length === PAGE)
  }, setError), [])
  useEffect(() => { load(); call<Group[]>('GET', 'groups').then(setGroups, setError) }, [load])
  return (
    <Section title={t.adminTabs.users} action={<Add title={t.addUser}>{(close) => <NewUser onDone={() => { close(); load() }} />}</Add>}>
      <ErrorText error={error} />
      <Rows>
        {users.map((u) => (
          <Row key={u.id} title={<bdi>{u.email}</bdi>} hint={t.usedTokens.replace('{n}', u.used.toLocaleString())}
            icon={<Avatar><AvatarFallback>{u.email[0]!.toUpperCase()}</AvatarFallback></Avatar>}
            badges={<>{u.admin && <Badge variant="secondary">{t.admin}</Badge>}{u.two_factor && <Badge variant="outline">{t.twoFactorBadge}</Badge>}{u.disabled && <Badge variant="destructive">{t.disabled}</Badge>}</>}>
            <UserForm user={u} me={u.id === me} groups={groups.filter((g) => g.id !== EVERYONE)} onChange={load} />
          </Row>
        ))}
      </Rows>
      {more && <Button variant="outline" className="mt-4" onClick={() => load(users.at(-1)?.id)}>{t.more}</Button>}
    </Section>
  )
}

function NewUser({ onDone }: { onDone: () => void }) {
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const work = useWork()
  return (
    <form onSubmit={work.submit(async () => { await call('POST', 'users', { email, password }); onDone() })}>
      <FieldGroup>
        <TextField label={t.email} type="email" dir="ltr" autoComplete="off" required value={email} onChange={(e) => setEmail(e.target.value)} />
        <TextField label={t.firstPassword} type="text" dir="ltr" autoComplete="off" required minLength={8} value={password} onChange={(e) => setPassword(e.target.value)} />
        <Submit work={work} label={t.addUser} />
      </FieldGroup>
    </form>
  )
}

function UserForm({ user, me, groups, onChange }: { user: Account; me: boolean; groups: Group[]; onChange: () => void }) {
  const [u, setU] = useState(user)
  const [password, setPassword] = useState('')
  const [resetting, setResetting] = useState(false)
  const work = useWork()
  useEffect(() => setU(user), [user])
  const save = work.submit(async () => {
    await call('POST', `users/${u.id}`, { admin: u.admin, disabled: u.disabled, token_limit: u.token_limit, groups: u.groups })
    if (password) await call('POST', `users/${u.id}/password`, { password })
    setPassword('')
    onChange()
  })
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <SwitchField label={t.admin} checked={u.admin} onChange={(admin) => setU({ ...u, admin })} />
        <SwitchField label={t.disabled} checked={u.disabled} disabled={me} onChange={(disabled) => setU({ ...u, disabled })} />
        <TextField label={t.monthlyLimit} hint={t.limitHint} type="number" min={0} dir="ltr" value={u.token_limit ?? ''} placeholder={t.sameAsAll} onChange={(e) => setU({ ...u, token_limit: e.target.value === '' ? null : Number(e.target.value) })} />
        {groups.length > 0 && (
          <FieldSet>
            <FieldLegend variant="label">{t.adminTabs.groups}</FieldLegend>
            <Choices items={groups.map((g) => ({ value: g.id, label: g.name }))} chosen={u.groups} onChange={(chosen) => setU({ ...u, groups: chosen })} />
          </FieldSet>
        )}
        {!me && <TextField label={t.newPassword} type="text" dir="ltr" autoComplete="off" minLength={8} value={password} placeholder={t.keep} onChange={(e) => setPassword(e.target.value)} />}
        <Submit work={work} label={t.save} saved>
          {user.two_factor && <Button type="button" variant="outline" onClick={() => setResetting(true)}>{t.resetTwoFactor}</Button>}
          {!me && <Delete name={user.email} hint={t.removeUserHint} className="ms-auto" onDelete={async () => { await call('DELETE', `users/${u.id}`); onChange() }} />}
        </Submit>
      </FieldGroup>
      <Sure open={resetting} onOpenChange={setResetting} title={t.resetTwoFactorSure.replace('{email}', () => user.email)} hint={t.resetTwoFactorHint} label={t.reset}
        onDo={async () => { await call('DELETE', `users/${u.id}/two-factor`); onChange() }} />
    </form>
  )
}

export function Groups({ servers }: { servers: Server[] }) {
  const [groups, setGroups] = useState<Group[]>([])
  const [tools, setTools] = useState<ToolServer[]>([])
  const [bases, setBases] = useState<Base[]>([])
  const [error, setError] = useState<unknown>()
  const load = useCallback(() => void call<Group[]>('GET', 'groups').then(setGroups, setError), [])
  useEffect(() => { load(); call<ToolServer[]>('GET', 'tool-servers').then(setTools, setError); call<Base[]>('GET', 'bases').then(setBases, setError) }, [load])
  return (
    <Section title={t.adminTabs.groups} hint={t.groupsHint} action={<Add title={t.addGroup}>{(close) => <NewGroup onDone={() => { close(); load() }} />}</Add>}>
      <ErrorText error={error} />
      <Rows>
        {groups.map((g) => <Row key={g.id} title={<bdi>{g.id === EVERYONE ? t.everyone : g.name}</bdi>}><GroupForm group={g} servers={servers} tools={tools} bases={bases} onChange={load} /></Row>)}
      </Rows>
    </Section>
  )
}

function NewGroup({ onDone }: { onDone: () => void }) {
  const [name, setName] = useState('')
  const work = useWork()
  return (
    <form onSubmit={work.submit(async () => { await call('POST', 'groups', { name }); onDone() })}>
      <FieldGroup>
        <TextField label={t.name} dir="auto" required value={name} onChange={(e) => setName(e.target.value)} />
        <Submit work={work} label={t.addGroup} />
      </FieldGroup>
    </form>
  )
}

function GroupForm({ group, servers, tools, bases, onChange }: { group: Group; servers: Server[]; tools: ToolServer[]; bases: Base[]; onChange: () => void }) {
  const [g, setG] = useState(group)
  const work = useWork()
  useEffect(() => setG(group), [group])
  const everyone = g.id === EVERYONE
  const grants = [...servers.map((s) => ({ value: `server:${s.id}`, label: s.name })), ...tools.map((s) => ({ value: `tools:${s.id}`, label: s.name })), ...bases.map((b) => ({ value: `base:${b.id}`, label: b.name })), { value: 'web_search', label: t.webSearch }, { value: 'files', label: t.storeFiles }, { value: 'share', label: t.shareChats }, { value: 'images', label: t.images }, { value: 'speech', label: t.speech }, { value: 'code', label: t.codeRun }, { value: 'git', label: t.git }]
  return (
    <form onSubmit={work.submit(async () => { await call('POST', `groups/${g.id}`, { name: g.name, grants: g.grants }); onChange() })}>
      <FieldGroup>
        {!everyone && <TextField label={t.name} dir="auto" required value={g.name} onChange={(e) => setG({ ...g, name: e.target.value })} />}
        <FieldSet>
          <FieldLegend variant="label">{t.mayUse}</FieldLegend>
          <Choices items={grants} chosen={g.grants} onChange={(chosen) => setG({ ...g, grants: chosen })} />
        </FieldSet>
        <Submit work={work} label={t.save} saved>
          {!everyone && <Delete name={group.name} className="ms-auto" onDelete={async () => { await call('DELETE', `groups/${g.id}`); onChange() }} />}
        </Submit>
      </FieldGroup>
    </form>
  )
}
