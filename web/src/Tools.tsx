import { CalendarIcon, CircleCheckIcon, RefreshCwIcon, WrenchIcon } from 'lucide-react'
import { useCallback, useEffect, useState } from 'react'
import { ApiError, call, type AllowedTool, type Ask, type CalendarServer, type Rule, type RuledTool, type ToolServer } from './api'
import { Alert, AlertDescription, AlertTitle } from './components/ui/alert'
import { Badge } from './components/ui/badge'
import { Button } from './components/ui/button'
import { CodeBlock, CodeBlockContent } from './components/ui/code-block'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia } from './components/ui/empty'
import { FieldGroup, FieldLegend, FieldSet } from './components/ui/field'
import { Skeleton } from './components/ui/skeleton'
import { Spinner } from './components/ui/spinner'
import { ErrorText, textOfError } from './ErrorText'
import { Add, Cards, Delete, Pick, PickField, Row, Rows, Section, Submit, SwitchField, TextField, useWork } from './forms'
import { t } from './i18n'

/** What reading the tools of a server led to. */
type Outcome = { id: number; count?: number; problem?: string; detail?: string }

export function Tools({ onUser }: { onUser: () => void }) {
  const [servers, setServers] = useState<ToolServer[]>()
  const [error, setError] = useState<unknown>()
  const load = useCallback(() => void call<ToolServer[]>('GET', 'tool-servers').then(setServers, setError), [])
  useEffect(load, [load])
  return (
    <>
      <Search />
      <Pictures />
      <Speech onUser={onUser} />
      <Code />
      <CalendarServers />
      <ToolRules />
      <Section title={t.toolServers} hint={t.toolServersHint} action={<Add title={t.addToolServer}>{() => <ServerForm onDone={load} />}</Add>}>
        <ErrorText error={error} />
        {servers?.length === 0 && (
          <Empty>
            <EmptyHeader><EmptyMedia variant="icon"><WrenchIcon /></EmptyMedia><EmptyDescription>{t.noToolServers}</EmptyDescription></EmptyHeader>
          </Empty>
        )}
        {!!servers?.length && (
          <Rows>
            {servers.map((s) => {
              const code = s.error?.split(' ')[0]
              return (
                <Row key={s.id} icon={<WrenchIcon className="size-4 shrink-0 text-muted-foreground" />} title={<bdi>{s.name}</bdi>} hint={<bdi>{s.url}</bdi>}
                  badges={code && <Badge variant="destructive" className="max-w-40"><span className="truncate">{t.errors[code] ?? code}</span></Badge>}>
                  <List server={s} onChange={load} />
                  <ServerForm server={s} onDone={load} />
                </Row>
              )
            })}
          </Rows>
        )}
      </Section>
    </>
  )
}

/** The servers where people may connect an account. */
function CalendarServers() {
  const [servers, setServers] = useState<CalendarServer[]>()
  const [error, setError] = useState<unknown>()
  const load = useCallback(() => void call<CalendarServer[]>('GET', 'calendar-servers').then(setServers, setError), [])
  useEffect(load, [load])
  return (
    <Section title={t.calendarServers} hint={t.calendarServersHint} action={<Add title={t.addCalendarServer}>{(close) => <CalendarServerForm onDone={() => { close(); load() }} />}</Add>}>
      <ErrorText error={error} />
      {servers?.length === 0 && (
        <Empty>
          <EmptyHeader><EmptyMedia variant="icon"><CalendarIcon /></EmptyMedia><EmptyDescription>{t.noCalendarServersYet}</EmptyDescription></EmptyHeader>
        </Empty>
      )}
      {!!servers?.length && (
        <Rows>
          {servers.map((s) => (
            <Row key={s.id} icon={<CalendarIcon className="size-4 shrink-0 text-muted-foreground" />} title={<bdi>{s.name}</bdi>} hint={<bdi>{s.url}</bdi>}>
              <Delete name={s.name} hint={t.removeCalendarServerHint} className="self-start" onDelete={async () => { await call('DELETE', `calendar-servers/${s.id}`); load() }} />
            </Row>
          ))}
        </Rows>
      )}
    </Section>
  )
}

function CalendarServerForm({ onDone }: { onDone: () => void }) {
  const [name, setName] = useState('')
  const [url, setUrl] = useState('')
  const work = useWork()
  const save = work.submit(async () => { await call('POST', 'calendar-servers', { name, url }); onDone() })
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <TextField label={t.name} hint={t.calendarServerName} dir="auto" required autoFocus maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />
        <TextField label={t.address} hint={/^http:/i.test(url.trim()) ? t.calendarServerOpen : undefined} dir="ltr" required value={url} placeholder="https://cloud.example.com" onChange={(e) => setUrl(e.target.value)} />
        <Submit work={work} label={t.addCalendarServer} />
      </FieldGroup>
    </form>
  )
}

/** Whether people are asked before a tool runs: what it does by itself, or what the admin chose. */
function RulePick({ tool, path }: { tool: RuledTool; path: string }) {
  const [rule, setRule] = useState<Rule>(tool.rule)
  const [error, setError] = useState<unknown>()
  const choose = (next: Rule) => {
    const old = rule
    setRule(next)
    setError(undefined)
    call('POST', path, { name: tool.name, rule: next }).catch((e) => { setRule(old); setError(e) })
  }
  return (
    <div className="flex flex-col items-end gap-1">
      <Pick<Rule> size="sm" aria-label={tool.name} value={rule} onChange={choose}
        items={[{ value: null, label: tool.asks ? t.ruleAsks : t.ruleRuns }, { value: 'ask', label: t.rules.ask }, { value: 'allow', label: t.rules.allow }]} />
      <ErrorText error={error} />
    </div>
  )
}

/** The tools of the app itself, whether people are asked before they run, and from how many tools of servers on models search for them. */
function ToolRules() {
  const [tools, setTools] = useState<RuledTool[]>()
  const [most, setMost] = useState<string>()
  const [error, setError] = useState<unknown>()
  const work = useWork()
  useEffect(() => {
    call<RuledTool[]>('GET', 'tool-rules').then(setTools, setError)
    call<Record<string, string>>('GET', 'settings').then((s) => setMost(s.tool_search ?? '20'), setError)
  }, [])
  if (!tools || most === undefined) return error ? <ErrorText error={error} /> : <Skeleton className="h-40" />
  const save = work.submit(() => call('POST', 'settings', { tool_search: most || '0' }))
  return (
    <Section title={t.toolRules} hint={t.toolRulesHint}>
      <div className="flex flex-col gap-6">
        <form onSubmit={save}>
          <FieldGroup>
            <TextField label={t.toolSearch} hint={t.toolSearchHint} type="number" dir="ltr" required min={0} max={10000} value={most} onChange={(e) => setMost(e.target.value)} />
            <Submit work={work} label={t.save} saved />
          </FieldGroup>
        </form>
        <FieldSet>
          <FieldLegend variant="label">{t.ownTools}</FieldLegend>
          <ul className="flex flex-col gap-2">
            {tools.map((x) => <li key={x.name} className="flex items-center justify-between gap-3"><bdi className="font-mono text-xs font-medium">{x.name}</bdi><RulePick tool={x} path="tool-rules" /></li>)}
          </ul>
        </FieldSet>
      </div>
    </Section>
  )
}

function List({ server, onChange }: { server: ToolServer; onChange: () => void }) {
  const [tools, setTools] = useState<RuledTool[]>()
  const [error, setError] = useState<unknown>()
  const work = useWork()
  useEffect(() => void call<typeof tools>('GET', `tool-servers/${server.id}`).then(setTools, setError), [server])
  const refresh = () => work.run(async () => {
    const r = await call<Outcome>('POST', `tool-servers/${server.id}/refresh`)
    onChange()
    if (r.problem) throw new ApiError(r.problem, r.detail)
  })
  return (
    <div className="flex flex-col items-start gap-4">
      {tools?.length === 0 && <p className="text-muted-foreground">{t.noTools}</p>}
      {!!tools?.length && (
        <ul className="flex w-full flex-col gap-2">
          {tools.map((x) => (
            <li key={x.name} className="flex items-start justify-between gap-3">
              <span className="min-w-0 wrap-anywhere"><bdi className="font-mono text-xs font-medium">{x.name}</bdi> <bdi className="text-muted-foreground">{x.description}</bdi></span>
              <RulePick tool={x} path={`tool-servers/${server.id}/rule`} />
            </li>
          ))}
        </ul>
      )}
      <ErrorText error={work.error ?? error} />
      <Button type="button" variant="outline" size="sm" disabled={work.busy} onClick={() => void refresh()}>{work.busy ? <Spinner data-icon="inline-start" /> : <RefreshCwIcon data-icon="inline-start" />}{work.busy ? t.testing : t.readAgain}</Button>
    </div>
  )
}

function ServerForm({ server, onDone }: { server?: ToolServer; onDone: () => void }) {
  const [name, setName] = useState(server?.name ?? '')
  const [url, setUrl] = useState(server?.url ?? '')
  const [apiKey, setApiKey] = useState('')
  const [ask, setAsk] = useState<Ask>(server?.ask ?? 'changes')
  const [count, setCount] = useState<number>()
  // A new server is stored even if its tools can't be read, so trying again has to change the same one.
  const [made, setMade] = useState(server?.id)
  const work = useWork()
  const kept = server?.has_key && url === server.url
  const save = work.submit(async () => {
    setCount(undefined)
    // Not sending a key keeps the stored one.
    const r = await call<Outcome>('POST', made ? `tool-servers/${made}` : 'tool-servers', { name, url, ask, api_key: apiKey || !kept ? apiKey : undefined })
    setMade(r.id)
    if (server) setApiKey('')
    onDone()
    if (r.problem) throw new ApiError(r.problem, r.detail)
    setCount(r.count)
  })
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <TextField label={t.name} dir="auto" required maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />
        <TextField label={t.address} dir="ltr" required value={url} placeholder="http://192.168.1.10:3000/mcp" onChange={(e) => setUrl(e.target.value)} />
        <TextField label={t.apiKey} dir="ltr" type="password" autoComplete="off" value={apiKey} placeholder={kept ? t.keep : ''} onChange={(e) => setApiKey(e.target.value)} />
        <PickField label={t.ask} hint={t.askHint} value={ask} onChange={setAsk} items={(['never', 'changes', 'always'] as const).map((value) => ({ value, label: t.asks[value] }))} />
        {count !== undefined && <Alert role="status"><CircleCheckIcon /><AlertTitle>{t.toolsFound.replace('{n}', String(count))}</AlertTitle></Alert>}
        <Submit work={work} label={made ? t.save : t.add} busyLabel={t.testing}>
          {server && <Delete name={server.name} className="ms-auto" onDelete={async () => { await call('DELETE', `tool-servers/${server.id}`); onDone() }} />}
        </Submit>
      </FieldGroup>
    </form>
  )
}

/** The server that makes pictures and videos. */
function Pictures() {
  const [url, setUrl] = useState<string>()
  const [saved, setSaved] = useState('')
  const [key, setKey] = useState('')
  const [hasKey, setHasKey] = useState(false)
  const [can, setCan] = useState<{ image: boolean; edit: boolean; video: boolean }>()
  const [error, setError] = useState<unknown>()
  const work = useWork()
  useEffect(() => void call<{ image_url: string; has_image_key: boolean }>('GET', 'settings').then((s) => { setUrl(s.image_url); setSaved(s.image_url); setHasKey(s.has_image_key) }, setError), [])
  if (url === undefined) return error ? <ErrorText error={error} /> : <Skeleton className="h-40" />
  const address = url.trim()
  // A key is only for the server it was entered for.
  const kept = hasKey && address === saved
  const save = work.submit(async () => {
    setCan(undefined)
    await call('POST', 'settings', { image_url: address, ...((key || !kept) && { image_key: key.trim() }) })
    setSaved(address)
    setHasKey(!!key || kept)
    setKey('')
    if (address) setCan(await call('POST', 'image-test'))
  })
  const list = can && [can.image && t.canImage, can.edit && t.canEdit, can.video && t.canVideo].filter((x) => x !== false)
  return (
    <Section title={t.images} hint={t.imagesHint}>
      <form onSubmit={save}>
        <FieldGroup>
          <TextField label={t.imagesAddress} hint={t.imagesOff} dir="ltr" value={url} placeholder="http://192.168.1.10:1234" onChange={(e) => { setUrl(e.target.value); setCan(undefined) }} />
          {address && <TextField label={t.apiKey} dir="ltr" type="password" autoComplete="off" value={key} placeholder={kept ? t.keep : ''} onChange={(e) => setKey(e.target.value)} />}
          {list && (
            <Alert role="status">
              <CircleCheckIcon />
              <AlertTitle>{list.length ? t.imagesWork : t.noModels}</AlertTitle>
              {list.length > 0 && <AlertDescription><ul className="flex flex-col gap-1">{list.map((x) => <li key={x}>{x}</li>)}</ul></AlertDescription>}
            </Alert>
          )}
          <Submit work={work} label={address ? t.saveAndTest : t.save} busyLabel={t.testing} saved={!address} />
        </FieldGroup>
      </form>
    </Section>
  )
}

/** Where each kind of speech server usually is, and its usual model. */
const EARS = {
  whisper: { url: '', hint: 'http://192.168.1.10:8080', model: '' },
  openai: { url: 'https://api.openai.com/v1', hint: 'https://api.openai.com/v1', model: 'gpt-transcribe' },
  elevenlabs: { url: '', hint: '', model: 'scribe_v3' },
}

function Speech({ onUser }: { onUser: () => void }) {
  const [kind, setKind] = useState<'' | keyof typeof EARS>()
  const [saved, setSaved] = useState({ kind: '', url: '', hasKey: false })
  const [url, setUrl] = useState('')
  const [model, setModel] = useState('')
  const [key, setKey] = useState('')
  const [works, setWorks] = useState(false)
  const [error, setError] = useState<unknown>()
  const work = useWork()
  useEffect(() => void call<{ speech_kind: '' | keyof typeof EARS; speech_url: string; speech_model: string; has_speech_key: boolean }>('GET', 'settings').then((s) => {
    setKind(s.speech_kind)
    setUrl(s.speech_url)
    setModel(s.speech_model)
    setSaved({ kind: s.speech_kind, url: s.speech_url, hasKey: s.has_speech_key })
  }, setError), [])
  if (kind === undefined) return error ? <ErrorText error={error} /> : <Skeleton className="h-40" />
  const address = kind === 'elevenlabs' ? '' : url.trim()
  // A key is only for the server it was entered for.
  const kept = saved.hasKey && kind === saved.kind && address === saved.url
  const choose = (k: typeof kind) => {
    setKind(k)
    setWorks(false)
    setKey('')
    if (k) { setUrl(k === saved.kind ? saved.url : EARS[k].url); setModel(EARS[k].model) }
  }
  const save = work.submit(async () => {
    setWorks(false)
    await call('POST', 'settings', { speech_kind: kind, speech_url: kind ? address : '', speech_model: kind && kind !== 'whisper' ? model.trim() : '', ...((key || !kept) && { speech_key: key.trim() }) })
    setSaved({ kind, url: address, hasKey: !!key || kept })
    setKey('')
    onUser()
    if (kind) { await call('POST', 'speech-test'); setWorks(true) }
  })
  return (
    <Section title={t.speech} hint={t.speechHint}>
      <form onSubmit={save}>
        <FieldGroup>
          <Cards label={t.speechWith} value={kind} onChange={choose} items={[{ value: '', label: t.off }, { value: 'whisper', label: 'whisper.cpp' }, { value: 'openai', label: t.likeOpenai }, { value: 'elevenlabs', label: 'ElevenLabs' }]} />
          {kind && kind !== 'elevenlabs' && <TextField label={t.address} hint={kind === 'whisper' ? t.whisperHint : undefined} dir="ltr" required value={url} placeholder={EARS[kind].hint} onChange={(e) => { setUrl(e.target.value); setWorks(false) }} />}
          {kind && <TextField label={kind === 'elevenlabs' ? t.apiKeyNeeded : t.apiKey} dir="ltr" type="password" autoComplete="off" required={kind === 'elevenlabs' && !kept} value={key} placeholder={kept ? t.keep : ''} onChange={(e) => setKey(e.target.value)} />}
          {kind && kind !== 'whisper' && <TextField label={t.model} dir="ltr" required value={model} onChange={(e) => { setModel(e.target.value); setWorks(false) }} />}
          {works && <Alert role="status"><CircleCheckIcon /><AlertTitle>{t.speechWorks}</AlertTitle><AlertDescription>{t.speechSecure}</AlertDescription></Alert>}
          <Submit work={work} label={kind ? t.saveAndTest : t.save} busyLabel={t.testing} saved={!kind} />
        </FieldGroup>
      </form>
    </Section>
  )
}

/** Programs in a sandbox: Python, JavaScript and Lua, each where it is installed. */
const LANGUAGES = [['python', 'Python'], ['javascript', 'JavaScript (Node.js)'], ['lua', 'Lua']] as const
type Tried = { language: string; version?: string; packages?: string; missing?: boolean; error?: string; detail?: string }

function Code() {
  const [on, setOn] = useState<boolean>()
  const [languages, setLanguages] = useState<Record<string, boolean>>({})
  const [memory, setMemory] = useState('')
  const [seconds, setSeconds] = useState('')
  const [works, setWorks] = useState<Tried[]>()
  const [error, setError] = useState<unknown>()
  const work = useWork()
  useEffect(() => void call<Record<string, string>>('GET', 'settings').then((s) => {
    setOn(s.code === '1')
    setLanguages(Object.fromEntries(LANGUAGES.map(([l]) => [l, s['code_' + l] !== '0'])))
    setMemory(s.code_mb ?? '')
    setSeconds(s.code_seconds ?? '')
  }, setError), [])
  if (on === undefined) return error ? <ErrorText error={error} /> : <Skeleton className="h-32" />
  const save = work.submit(async () => {
    setWorks(undefined)
    await call('POST', 'settings', { code: on ? '1' : '0', code_mb: memory, code_seconds: seconds, ...Object.fromEntries(LANGUAGES.map(([l]) => ['code_' + l, languages[l] ? '1' : '0'])) })
    if (!on) return
    // Where it doesn't work, models shouldn't be told that it does.
    try { setWorks((await call<{ languages: Tried[] }>('POST', 'code-test')).languages) } catch (e) { await call('POST', 'settings', { code: '0' }); throw e }
  })
  const name = (l: string) => LANGUAGES.find(([w]) => w === l)?.[1] ?? l
  const python = works?.find((w) => w.language === 'python' && w.version)
  return (
    <Section title={t.codeRun} hint={t.codeHint}>
      <form onSubmit={save}>
        <FieldGroup>
          <SwitchField label={t.codeOn} checked={on} onChange={(v) => { setOn(v); setWorks(undefined) }} />
          {on && (
            <>
              <FieldSet>
                <FieldLegend variant="label">{t.codeLanguages}</FieldLegend>
                {LANGUAGES.map(([l, label]) => <SwitchField key={l} label={label} checked={languages[l] ?? true} onChange={(v) => { setLanguages({ ...languages, [l]: v }); setWorks(undefined) }} />)}
              </FieldSet>
              <div className="grid gap-4 sm:grid-cols-2">
                <TextField label={t.codeMemory} type="number" dir="ltr" required min={128} max={16384} value={memory} onChange={(e) => setMemory(e.target.value)} />
                <TextField label={t.codeSeconds} type="number" dir="ltr" required min={1} max={300} value={seconds} onChange={(e) => setSeconds(e.target.value)} />
              </div>
            </>
          )}
          {works && (
            <Alert role="status">
              <CircleCheckIcon />
              <AlertTitle>{t.codeWorks}</AlertTitle>
              <AlertDescription>
                <ul>
                  {works.map((w) => (
                    <li key={w.language}>
                      {w.version ? <bdi dir="ltr">{t.codeVersion.replace('{l}', name(w.language)).replace('{v}', w.version)}</bdi>
                        : w.missing ? t.codeMissing.replace('{l}', name(w.language))
                        : <>{t.codeBroken.replace('{l}', name(w.language))} {textOfError(new ApiError(w.error ?? '', w.detail))}</>}
                    </li>
                  ))}
                </ul>
                {python && <p>{python.packages ? t.codePackages.replace('{p}', python.packages.split(' ').join(', ')) : t.codeBare}</p>}
              </AlertDescription>
            </Alert>
          )}
          <Submit work={work} label={on ? t.saveAndTest : t.save} busyLabel={t.testing} saved={!on} />
        </FieldGroup>
      </form>
    </Section>
  )
}

function Search() {
  const [kind, setKind] = useState<string>()
  const [url, setUrl] = useState('')
  const [key, setKey] = useState('')
  const [kept, setKept] = useState(false)
  const [titles, setTitles] = useState<string[]>()
  const [error, setError] = useState<unknown>()
  const work = useWork()
  useEffect(() => void call<{ search_kind: string; search_url: string; has_search_key: boolean }>('GET', 'settings').then((s) => { setKind(s.search_kind); setUrl(s.search_url); setKept(s.has_search_key) }, setError), [])
  if (kind === undefined) return error ? <ErrorText error={error} /> : <Skeleton className="h-40" />
  const save = work.submit(async () => {
    setTitles(undefined)
    await call('POST', 'settings', { search_kind: kind, search_url: url.trim(), ...(key && { search_key: key.trim() }) })
    if (key) { setKept(true); setKey('') }
    if (kind) setTitles((await call<{ titles: string[] }>('POST', 'search-test')).titles)
  })
  return (
    <Section title={t.webSearch}>
      <form onSubmit={save}>
        <FieldGroup>
          <Cards label={t.searchWith} value={kind} onChange={(k) => { setKind(k); setTitles(undefined) }} items={[{ value: '', label: t.off }, { value: 'brave', label: 'Brave Search' }, { value: 'searxng', label: 'SearXNG' }]} />
          {kind === 'brave' && <TextField label={t.apiKeyNeeded} dir="ltr" type="password" autoComplete="off" required={!kept} value={key} placeholder={kept ? t.keep : ''} onChange={(e) => setKey(e.target.value)} />}
          {kind === 'searxng' && (
            <>
              <TextField label={t.address} hint={t.searxngHint} dir="ltr" required value={url} placeholder="http://192.168.1.10:8888" onChange={(e) => setUrl(e.target.value)} />
              <CodeBlock size="sm" dir="ltr"><CodeBlockContent>{'search:\n  formats:\n    - html\n    - json'}</CodeBlockContent></CodeBlock>
            </>
          )}
          {titles && (
            <Alert role="status">
              <CircleCheckIcon />
              <AlertTitle>{titles.length ? t.searchWorks : t.noHits}</AlertTitle>
              {titles.length > 0 && <AlertDescription><ul className="flex flex-col gap-1">{titles.slice(0, 3).map((x, i) => <li key={i} dir="auto">{x}</li>)}</ul></AlertDescription>}
            </Alert>
          )}
          <Submit work={work} label={kind ? t.saveAndTest : t.save} busyLabel={t.testing} saved={!kind} />
        </FieldGroup>
      </form>
    </Section>
  )
}

/** The tools that this user allows to run without being asked. */
export function AllowedTools() {
  const [tools, setTools] = useState<AllowedTool[]>()
  const [error, setError] = useState<unknown>()
  const load = useCallback(() => void call<AllowedTool[]>('GET', 'allowed-tools').then(setTools, setError), [])
  useEffect(load, [load])
  const remove = (id: number) => { setError(undefined); call('DELETE', `allowed-tools/${id}`).then(load, setError) }
  return (
    <Section title={t.allowedTools} hint={t.allowedToolsHint}>
      <ErrorText error={error} />
      {tools?.length === 0 && <p className="text-sm text-muted-foreground">{t.noAllowedTools}</p>}
      {!!tools?.length && (
        <ul className="flex flex-col gap-2">
          {tools.map((x) => (
            <li key={x.id} className="flex items-center justify-between gap-3">
              <span className="min-w-0 wrap-anywhere"><bdi className="font-mono text-xs font-medium">{x.name}</bdi> <bdi className="text-muted-foreground">{x.server ?? t.ownTool}</bdi></span>
              <Button type="button" size="sm" variant="outline" onClick={() => remove(x.id)}>{t.remove}</Button>
            </li>
          ))}
        </ul>
      )}
    </Section>
  )
}
