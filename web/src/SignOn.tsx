import { FileUpIcon, KeyRoundIcon } from 'lucide-react'
import { useCallback, useEffect, useRef, useState } from 'react'
import { call, type Sso, type SsoKind, type User } from './api'
import { Button } from './components/ui/button'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia } from './components/ui/empty'
import { FieldGroup } from './components/ui/field'
import { ErrorText } from './ErrorText'
import { Add, AreaField, CopyField, Delete, PickField, Row, Rows, Section, Submit, SwitchField, TextField, useWork } from './forms'
import { t } from './i18n'

type Kind = SsoKind
type SignOnServer = { id: number; name: string; kind: Kind; address: string; client_id: string; has_secret: boolean; domains: string; joins: boolean; team_id?: string; key_id?: string; /** SAML: the address of this site that answers are for; empty if saved before there was one. */ site?: string }

/** Goes to another service to sign in, or to connect the account of who is signed in. */
export async function goTo(s: Sso) { location.href = (await call<{ url: string }>('POST', `sso/${s.id}`, { origin: location.origin })).url }

/** How it went, when the browser comes back from there. Only says it once. */
export function cameBack() {
  const back = new URLSearchParams(location.search)
  if (location.search) history.replaceState(null, '', location.pathname)
  return { problem: back.get('problem'), connected: back.has('connected') }
}

/** The services that the user can sign in with from now on. */
export function Connections({ user, services, onUser }: { user: User; services: Sso[]; onUser: () => void }) {
  const work = useWork()
  if (!services.length) return null
  return (
    <Section title={t.signOn} hint={t.connectHint}>
      <FieldGroup>
        {services.map((s) => (
          <div key={s.id} className="flex items-center gap-3">
            <KeyRoundIcon className="size-4 shrink-0 text-muted-foreground" />
            <bdi className="min-w-0 flex-1 truncate font-medium">{s.name}</bdi>
            {user.connected.includes(s.id)
              ? <Button variant="outline" size="sm" aria-label={`${t.disconnect}: ${s.name}`} disabled={work.busy || (!user.password && user.connected.length < 2)} onClick={() => void work.run(async () => { await call('DELETE', `sso/${s.id}`); onUser() })}>{t.disconnect}</Button>
              : <Button variant="outline" size="sm" aria-label={`${t.connect}: ${s.name}`} disabled={work.busy} onClick={() => void work.run(() => goTo(s))}>{t.connect}</Button>}
          </div>
        ))}
        <ErrorText error={work.error} />
      </FieldGroup>
    </Section>
  )
}

/** The services that an admin has set up. */
export function SignOn({ onUser }: { onUser: () => void }) {
  const [servers, setServers] = useState<SignOnServer[]>()
  const [error, setError] = useState<unknown>()
  const load = useCallback(() => void call<SignOnServer[]>('GET', 'sso-servers').then(setServers, setError), [])
  useEffect(load, [load])
  const done = () => { load(); onUser() }
  return (
    <Section title={t.signOn} hint={t.signOnHint} action={<Add title={t.addSignOn}>{(close) => <SignOnForm onDone={() => { done(); close() }} />}</Add>}>
      <ErrorText error={error} />
      {servers?.length === 0 && <Empty><EmptyHeader><EmptyMedia variant="icon"><KeyRoundIcon /></EmptyMedia><EmptyDescription>{t.noSignOn}</EmptyDescription></EmptyHeader></Empty>}
      {!!servers?.length && (
        <Rows>
          {servers.map((s) => <Row key={s.id} icon={<KeyRoundIcon className="size-4 shrink-0 text-muted-foreground" />} title={<bdi>{s.name}</bdi>} hint={<bdi>{s.address || s.client_id}</bdi>}><SignOnForm server={s} onDone={done} /></Row>)}
        </Rows>
      )}
    </Section>
  )
}

const names: Record<Kind, string> = { google: 'Google', microsoft: 'Microsoft', github: 'GitHub', discord: 'Discord', facebook: 'Facebook', apple: 'Apple', oidc: '', saml: '' }
/** Anybody can have an account there. */
const anyone = (k: Kind) => k === 'google' || k === 'github' || k === 'discord' || k === 'facebook' || k === 'apple'

function SignOnForm({ server, onDone }: { server?: SignOnServer; onDone: () => void }) {
  const [kind, setKind] = useState<Kind>(server?.kind ?? 'google')
  const [name, setName] = useState(server?.name ?? names.google)
  const [address, setAddress] = useState(server?.address ?? '')
  const [client, setClient] = useState(server?.client_id ?? '')
  const [secret, setSecret] = useState('')
  const [team, setTeam] = useState(server?.team_id ?? '')
  const [key, setKey] = useState(server?.key_id ?? '')
  const [metadata, setMetadata] = useState('')
  // The site the admin is on now, unless one was saved.
  const [site, setSite] = useState(server?.site || location.origin)
  const [joins, setJoins] = useState(server?.joins ?? false)
  const [domains, setDomains] = useState(server?.domains.replaceAll(' ', ', ') ?? '')
  const work = useWork()
  const same = kind === server?.kind
  const typed = kind === 'microsoft' || kind === 'oidc'
  const kept = server?.has_secret && same && (!typed || address.trim() === server.address)
  const save = work.submit(async () => {
    // Not sending a secret keeps the stored one.
    const keep = (v: string) => (v.trim() || !kept ? v.trim() : undefined)
    const body = kind === 'saml' ? { name, kind, joins, domains, metadata: metadata.trim() || undefined, site: site.trim() }
      : kind === 'apple' ? { name, kind, client_id: client.trim(), team_id: team.trim(), key_id: key.trim(), joins, domains, secret: keep(secret) }
      : { name, kind, address: typed ? address.trim() : '', client_id: client.trim(), joins, domains, secret: keep(secret) }
    await call('POST', server ? `sso-servers/${server.id}` : 'sso-servers', body)
    setSecret('')
    setMetadata('')
    onDone()
  })
  const kinds: Kind[] = ['google', 'microsoft', 'github', 'discord', 'facebook', 'apple', 'oidc', 'saml']
  const other = { oidc: 'OpenID Connect', saml: 'SAML' } as Record<Kind, string>
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <PickField<Kind> label={t.service} value={kind} onChange={(k) => { setKind(k); if (Object.values(names).includes(name)) setName(names[k]) }} items={kinds.map((k) => ({ value: k, label: names[k] || other[k] }))} />
        {kind !== 'saml' && <CopyField label={t.returnAddress} hint={t.returnHints[kind as Exclude<Kind, 'saml'>]} value={location.origin + '/api/sso/callback'} />}
        {kind === 'saml' && <>
          <TextField label={t.samlSite} hint={t.samlSiteHint} dir="ltr" type="url" required value={site} placeholder="https://chat.example.com" onChange={(e) => setSite(e.target.value)} />
          {server && same ? <CopyField label={t.samlEntity} hint={t.samlEntityHint} value={`${site.trim().replace(/\/+$/, '')}/api/sso/${server.id}/metadata`} /> : <p className="text-sm text-muted-foreground">{t.samlEntityLater}</p>}
          <CopyField label={t.samlAcs} hint={t.samlAcsHint} value={site.trim().replace(/\/+$/, '') + '/api/sso/acs'} />
        </>}
        <TextField label={t.name} hint={t.signOnName} dir="auto" required maxLength={60} value={name} onChange={(e) => setName(e.target.value)} />
        {kind === 'microsoft' && <TextField label={t.tenant} hint={t.tenantHint} dir="ltr" required value={address} placeholder="00000000-0000-0000-0000-000000000000" onChange={(e) => setAddress(e.target.value)} />}
        {kind === 'oidc' && <TextField label={t.address} hint={t.issuerHint} dir="ltr" required value={address} placeholder="https://auth.example.com" onChange={(e) => setAddress(e.target.value)} />}
        {kind === 'saml' ? <>
          {server && same && <>
            <TextField label={t.samlIdp} dir="ltr" readOnly value={server.client_id} />
            <TextField label={t.samlSignIn} dir="ltr" readOnly value={server.address} />
          </>}
          <FileArea label={t.samlMetadata} hint={t.samlMetadataHint} accept=".xml,application/xml,text/xml" pick={t.pickXml} required={!(server && same)} placeholder={server && same ? t.keep : '<EntityDescriptor …>'} value={metadata} onChange={setMetadata} />
        </> : <>
          <TextField label={kind === 'apple' ? t.servicesId : t.clientId} dir="ltr" autoComplete="off" required value={client} placeholder={kind === 'apple' ? 'com.example.chat' : undefined} onChange={(e) => setClient(e.target.value)} />
          {kind === 'apple' ? <>
            <TextField label={t.teamId} hint={t.teamIdHint} dir="ltr" autoComplete="off" required minLength={10} maxLength={10} value={team} onChange={(e) => setTeam(e.target.value)} />
            <TextField label={t.keyId} hint={t.keyIdHint} dir="ltr" autoComplete="off" required minLength={10} maxLength={10} value={key} onChange={(e) => setKey(e.target.value)} />
            <FileArea label={t.privateKey} hint={t.privateKeyHint} accept=".p8" pick={t.pickP8} required={!kept} placeholder={kept ? t.keep : '-----BEGIN PRIVATE KEY-----'} value={secret} onChange={setSecret} />
          </> : <TextField label={t.clientSecret} dir="ltr" type="password" autoComplete="off" required={kind !== 'oidc' && !kept} value={secret} placeholder={kept ? t.keep : ''} onChange={(e) => setSecret(e.target.value)} />}
        </>}
        <SwitchField label={t.letJoin} hint={t.letJoinHint} checked={joins} onChange={setJoins} />
        {joins && <TextField label={t.onlyDomains} hint={anyone(kind) && !domains ? t.anyAccount.replace('{name}', () => names[kind]) : t.onlyDomainsHint} dir="ltr" value={domains} placeholder="example.com, example.org" onChange={(e) => setDomains(e.target.value)} />}
        <Submit work={work} label={server ? t.save : t.add} busyLabel={t.testing} saved>
          {server && <Delete name={server.name} hint={t.signOnGone} className="ms-auto" onDelete={async () => { await call('DELETE', `sso-servers/${server.id}`); onDone() }} />}
        </Submit>
      </FieldGroup>
    </form>
  )
}

/** A text that can also be read from a file, like a key or XML metadata. */
function FileArea({ label, hint, accept, pick, value, onChange, ...area }: { label: string; hint: string; accept: string; pick: string; value: string; onChange: (text: string) => void; required?: boolean; placeholder?: string }) {
  const chooser = useRef<HTMLInputElement>(null)
  return (
    <div className="flex flex-col gap-2">
      <AreaField label={label} hint={hint} dir="ltr" spellCheck={false} autoComplete="off" className="max-h-48 font-mono text-xs" value={value} onChange={(e) => onChange(e.target.value)} {...area} />
      <input ref={chooser} type="file" accept={accept} hidden onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ''; if (f) void f.text().then(onChange) }} />
      <Button type="button" variant="outline" size="sm" className="self-start" onClick={() => chooser.current?.click()}><FileUpIcon data-icon="inline-start" />{pick}</Button>
    </div>
  )
}
