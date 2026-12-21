import { CheckIcon, CopyIcon, KeyRoundIcon } from 'lucide-react'
import { useCallback, useEffect, useId, useState } from 'react'
import { call, type ApiKey } from './api'
import { Button } from './components/ui/button'
import { Field, FieldDescription, FieldGroup, FieldLabel } from './components/ui/field'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from './components/ui/input-group'
import { Skeleton } from './components/ui/skeleton'
import { copy } from './copy'
import { ErrorText } from './ErrorText'
import { Add, Row, Rows, Section, Submit, Sure, SwitchField, TextField, useWork } from './forms'
import { lang, t } from './i18n'

/** As many as the server sends at once. */
const PAGE = 100

/** Keys with which other programs use ChatTower like an OpenAI model. Admins also turn the API on and see everyone's keys. */
/** The user's own keys, and where to point a program. */
export function ApiKeys() {
  const [on, setOn] = useState(false)
  const [list, setList] = useState<ApiKey[]>()
  const [error, setError] = useState<unknown>()
  const load = useCallback(async () => {
    const m = await call<{ on: boolean; list: ApiKey[] }>('GET', 'keys')
    setOn(m.on)
    setList(m.list)
  }, [])
  useEffect(() => { load().catch(setError) }, [load])
  if (!list) return error ? <ErrorText error={error} /> : <Skeleton className="h-48" />
  return (
    <>
      <Section title={t.api} hint={t.apiHint}>
        {on ? <CopyField label={t.apiAddress} hint={t.apiAddressHint} value={`${location.origin}/v1`} /> : <p className="text-sm text-muted-foreground">{t.apiOff}</p>}
        <ErrorText error={error} />
      </Section>
      <Section title={t.apiKeys} hint={t.apiKeysHint} action={on && <Add title={t.addApiKey}>{(close) => <NewKey onMade={() => void load().catch(setError)} onClose={close} />}</Add>}>
        {!list.length ? <p className="text-sm text-muted-foreground">{t.noApiKeys}</p> : (
          <Rows>{list.map((k) => <KeyRow key={k.id} k={k} onGone={() => load()} />)}</Rows>
        )}
      </Section>
    </>
  )
}

/** For the admin: whether the API is on, and everyone's keys. */
export function ApiAdmin() {
  const [on, setOn] = useState<boolean>()
  const [all, setAll] = useState<ApiKey[]>([])
  const [error, setError] = useState<unknown>()
  const load = useCallback(async () => {
    const [m, page] = await Promise.all([call<{ on: boolean }>('GET', 'keys'), call<ApiKey[]>('GET', 'api-keys')])
    setOn(m.on)
    setAll(page)
  }, [])
  useEffect(() => { load().catch(setError) }, [load])
  const flip = (next: boolean) => {
    setOn(next)
    setError(undefined)
    call('POST', 'settings', { api: next ? '1' : '0' }).catch((e) => { setOn(!next); setError(e) })
  }
  const more = () => call<ApiKey[]>('GET', `api-keys?skip=${all.length}`).then((page) => setAll([...all, ...page]), setError)
  if (on === undefined) return error ? <ErrorText error={error} /> : <Skeleton className="h-48" />
  return (
    <>
      <Section title={t.api} hint={t.apiHint}>
        <FieldGroup>
          <SwitchField label={t.apiOn} hint={t.apiOnHint} checked={on} onChange={flip} />
          {on && <CopyField label={t.apiAddress} hint={t.apiAddressHint} value={`${location.origin}/v1`} />}
        </FieldGroup>
        <ErrorText error={error} />
      </Section>
      <Section title={t.allApiKeys} hint={t.allApiKeysHint}>
        {!all.length ? <p className="text-sm text-muted-foreground">{t.noApiKeys}</p> : <Rows>{all.map((k) => <KeyRow key={k.id} k={k} onGone={() => load()} />)}</Rows>}
        {!!all.length && all.length % PAGE === 0 && <Button variant="outline" size="sm" className="mt-6" onClick={() => void more()}>{t.more}</Button>}
      </Section>
    </>
  )
}

const day = (s: number) => new Intl.DateTimeFormat(lang, { dateStyle: 'medium' }).format(new Date(s * 1000))

function KeyRow({ k, onGone }: { k: ApiKey; onGone: () => Promise<unknown> }) {
  const [sure, setSure] = useState(false)
  const when = [t.apiKeyMade.replace('{date}', day(k.created)), k.used ? t.apiKeyUsed.replace('{date}', day(k.used)) : t.apiKeyUnused].join(' · ')
  return (
    <Row icon={<KeyRoundIcon className="size-4 shrink-0 text-muted-foreground" />} title={<bdi>{k.email ? `${k.name} (${k.email})` : k.name}</bdi>} hint={<><bdi dir="ltr">{k.hint}</bdi> · {when}</>}>
      <div>
        <Button type="button" variant="destructive" onClick={() => setSure(true)}>{t.revokeApiKey}</Button>
        <Sure open={sure} onOpenChange={setSure} title={k.name} hint={t.revokeApiKeyHint} label={t.revokeApiKey} onDo={async () => { await call('DELETE', `${k.email ? 'api-keys' : 'keys'}/${k.id}`); await onGone() }} />
      </div>
    </Row>
  )
}

/** Names a new key, and then shows it this one time. */
function NewKey({ onMade, onClose }: { onMade: () => void; onClose: () => void }) {
  const [name, setName] = useState('')
  const [key, setKey] = useState('')
  const work = useWork()
  const make = work.submit(async () => {
    setKey((await call<{ id: number; key: string }>('POST', 'keys', { name })).key)
    onMade()
  })
  if (key) {
    return (
      <FieldGroup>
        <CopyField label={name} hint={t.newApiKey} value={key} />
        <Button type="button" className="self-start" onClick={onClose}>{t.close}</Button>
      </FieldGroup>
    )
  }
  return (
    <form onSubmit={make}>
      <FieldGroup>
        <TextField label={t.name} hint={t.apiKeyNameHint} required maxLength={200} autoFocus value={name} onChange={(e) => setName(e.target.value)} />
        <Submit work={work} label={t.makeApiKey} />
      </FieldGroup>
    </form>
  )
}

function CopyField({ label, hint, value }: { label: string; hint: string; value: string }) {
  const id = useId()
  const [copied, setCopied] = useState(false)
  const press = async () => { setCopied(await copy(value)); setTimeout(() => setCopied(false), 2000) }
  return (
    <Field>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <InputGroup>
        <InputGroupInput id={id} dir="ltr" readOnly aria-describedby={id + 'hint'} value={value} onFocus={(e) => e.target.select()} />
        <InputGroupAddon align="inline-end"><InputGroupButton onClick={() => void press()}>{copied ? <CheckIcon /> : <CopyIcon />}{copied ? t.copied : t.copy}</InputGroupButton></InputGroupAddon>
      </InputGroup>
      <FieldDescription id={id + 'hint'}>{hint}</FieldDescription>
    </Field>
  )
}
