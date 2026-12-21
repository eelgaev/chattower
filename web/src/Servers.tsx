import { CircleCheckIcon, PlugZapIcon, SearchIcon, ServerIcon, TriangleAlertIcon } from 'lucide-react'
import { useCallback, useEffect, useState } from 'react'
import { call, type Fixed, type Model, type Server } from './api'
import { Alert, AlertDescription, AlertTitle } from './components/ui/alert'
import { Checkbox } from './components/ui/checkbox'
import { Button } from './components/ui/button'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia } from './components/ui/empty'
import { FieldGroup } from './components/ui/field'
import { Input } from './components/ui/input'
import { InputGroup, InputGroupAddon, InputGroupInput } from './components/ui/input-group'
import { Skeleton } from './components/ui/skeleton'
import { Spinner } from './components/ui/spinner'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from './components/ui/table'
import { ErrorText } from './ErrorText'
import { Add, Cards, Delete, Pick, PickField, Row, Rows, Section, Submit, TextField, useWork } from './forms'
import { t } from './i18n'
import { facts, PROGRAMS } from './ModelPicker'

/** What a model can take, as the server says or an admin corrects. */
const abilities = ['vision', 'audio', 'video', 'tools'] as const
type Ability = (typeof abilities)[number]

// The usual address of each program on the same computer, and of each provider.
const kinds = [
  { kind: 'llamacpp', name: 'llama.cpp', url: 'http://127.0.0.1:8080' },
  { kind: 'legion', name: 'Legion', url: 'http://127.0.0.1:8090' },
  { kind: 'vllm', name: 'vLLM', url: 'http://127.0.0.1:8000' },
  { kind: 'sglang', name: 'SGLang', url: 'http://127.0.0.1:30000' },
  { kind: 'proxy', name: 'LiteLLM, simple-llm-proxy', url: 'http://127.0.0.1:4000' },
  { kind: 'openai', name: 'OpenAI', url: 'https://api.openai.com/v1' },
  { kind: 'anthropic', name: 'Anthropic', url: 'https://api.anthropic.com/v1' },
  { kind: 'google', name: 'Google Gemini', url: 'https://generativelanguage.googleapis.com/v1beta' },
  { kind: 'claude_code', name: 'Claude Code', url: 'https://api.anthropic.com/v1' },
  { kind: 'codex', name: 'Codex', url: 'https://api.openai.com/v1' },
  { kind: 'opencode', name: 'opencode', url: 'https://opencode.ai/zen/v1' },
  { kind: 'other', name: '', url: '' },
]
/** Whose terms count for the programs. */
const companies: Record<string, string> = { claude_code: 'Anthropic', codex: 'OpenAI', opencode: 'OpenCode' }
const cloud = ['openai', 'anthropic', 'google']
const nameOf = (kind?: string) => kinds.find((k) => k.kind === kind)?.name || t.other

export function Servers({ servers, onChange }: { servers: Server[]; onChange: () => void }) {
  return (
    <Section title={t.adminTabs.servers} hint={t.serversHint} action={<Add title={t.add}>{(close) => <ServerForm onDone={() => { close(); onChange() }} />}</Add>}>
      {servers.length ? (
        <Rows>
          {servers.map((s) => (
            <Row key={s.id} icon={<ServerIcon className="size-4 shrink-0 text-muted-foreground" />} title={<bdi>{s.name}</bdi>} hint={<bdi>{nameOf(s.kind)} · {s.base_url}</bdi>}>
              <Models server={s} onChange={onChange} />
              <ServerForm server={s} onDone={onChange} />
            </Row>
          ))}
        </Rows>
      ) : (
        <Empty>
          <EmptyHeader><EmptyMedia variant="icon"><ServerIcon /></EmptyMedia><EmptyDescription>{t.noServers}</EmptyDescription></EmptyHeader>
        </Empty>
      )}
    </Section>
  )
}

function ServerForm({ server, onDone }: { server?: Server; onDone: () => void }) {
  const [kind, setKind] = useState(server?.kind ?? kinds[0]!.kind)
  const [name, setName] = useState(server?.name ?? '')
  const [url, setUrl] = useState(server?.base_url ?? kinds[0]!.url)
  const [apiKey, setApiKey] = useState('')
  const [found, setFound] = useState<Model[]>()
  const [program, setProgram] = useState(server?.program ?? '')
  const [accept, setAccept] = useState(server?.kind === kind && PROGRAMS.includes(kind))
  const [version, setVersion] = useState<string>()
  const local = PROGRAMS.includes(kind)
  const work = useWork()
  const testing = useWork()

  const kept = server?.has_key && url === server.base_url
  const body = {
    kind, base_url: url, name: name || kinds.find((k) => k.kind === kind)?.name || '',
    // Not sending a key keeps the stored one.
    api_key: apiKey || !kept ? apiKey : undefined, default_model: server?.default_model ?? undefined,
    ...(local && { program: program.trim(), accept }),
  }
  const test = () => testing.run(async () => {
    work.setError(undefined)
    setFound(undefined)
    setVersion(undefined)
    const r = await call<{ models?: Model[]; version?: string }>('POST', 'servers/test', body)
    setFound(r.models)
    setVersion(r.version)
  })
  const save = work.submit(async () => {
    testing.setError(undefined)
    setFound(undefined)
    await call('POST', server ? `servers/${server.id}` : 'servers', body)
    setApiKey('')
    onDone()
  })
  const choose = (kind: string) => { setKind(kind); if (!server) setUrl(kinds.find((k) => k.kind === kind)!.url); setFound(undefined); setVersion(undefined); setAccept(false) }
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <Cards label={t.kind} value={kind} onChange={choose} items={kinds.map((k) => ({ value: k.kind, label: k.name || t.other }))} />
        <TextField label={t.address} dir="ltr" required value={url} placeholder="http://192.168.1.10:8000" onChange={(e) => { setUrl(e.target.value); setFound(undefined) }} />
        {local && <p className="text-sm text-muted-foreground">{t.programHint}</p>}
        {local && <TextField label={t.programPath} hint={t.programPathHint} dir="ltr" value={program} placeholder="/usr/bin/…" onChange={(e) => { setProgram(e.target.value); setVersion(undefined) }} />}
        {!local && <TextField label={cloud.includes(kind) ? t.apiKeyNeeded : t.apiKey} dir="ltr" type="password" autoComplete="off" required={cloud.includes(kind) && !kept} value={apiKey} placeholder={kept ? t.keep : ''} onChange={(e) => setApiKey(e.target.value)} />}
        <TextField label={t.name} dir="auto" value={name} placeholder={nameOf(kind)} onChange={(e) => setName(e.target.value)} />
        {local && !(server?.kind === kind) && (
          <Alert>
            <TriangleAlertIcon />
            <AlertTitle>{t.riskTitle}</AlertTitle>
            <AlertDescription>
              <p>{t.risk.replace('{name}', nameOf(kind)).replace('{company}', companies[kind]!)}</p>
              <label className="mt-2 flex items-center gap-2 font-medium text-foreground"><Checkbox checked={accept} onCheckedChange={(on) => setAccept(on === true)} />{t.riskAccept}</label>
            </AlertDescription>
          </Alert>
        )}
        <ErrorText error={testing.error} />
        {version && <Alert role="status"><CircleCheckIcon /><AlertTitle>{t.programWorks.replace('{v}', version)}</AlertTitle></Alert>}
        {found && (
          <Alert role="status">
            {found.length ? <CircleCheckIcon /> : <PlugZapIcon />}
            <AlertTitle>{found.length ? t.found : t.noModels}</AlertTitle>
            {found.length > 0 && (
              <AlertDescription>
                <ul className="flex flex-col gap-1">
                  {found.slice(0, 20).map((m) => <li key={m.name} className="wrap-anywhere"><bdi className="font-medium text-foreground">{m.name}</bdi> {facts(m)}</li>)}
                  {found.length > 20 && <li>{t.andMore.replace('{n}', String(found.length - 20))}</li>}
                </ul>
              </AlertDescription>
            )}
          </Alert>
        )}
        <Submit work={work} label={server ? t.save : t.add} saved={!!server} disabled={local && !accept}>
          {!server && <Button type="button" variant="outline" disabled={testing.busy || !url} onClick={() => void test()}>{testing.busy && <Spinner data-icon="inline-start" />}{testing.busy ? t.testing : t.test}</Button>}
          {server && <Delete name={server.name} className="ms-auto" onDelete={async () => { await call('DELETE', `servers/${server.id}`); onDone() }} />}
        </Submit>
      </FieldGroup>
    </form>
  )
}

/** What the server says about its models, with the admin's corrections. */
function Models({ server, onChange }: { server: Server; onChange: () => void }) {
  const [models, setModels] = useState<Model[]>()
  const [words, setWords] = useState('')
  const [error, setError] = useState<unknown>()
  const load = useCallback(() => void call<{ models: Model[] }>('GET', `servers/${server.id}/models`).then((r) => { setModels(r.models); setError(undefined) }, setError), [server.id])
  useEffect(load, [load])

  const correct = (m: Model, change: Partial<Fixed>) => {
    const fixed = { context: null, vision: null, audio: null, video: null, tools: null, ...m.fixed, ...change }
    call('POST', `servers/${server.id}/model`, { model: m.name, ...fixed }).then(load, setError)
  }
  const prefer = (model: string | null) => void call('POST', `servers/${server.id}`, { kind: server.kind, name: server.name, base_url: server.base_url, default_model: model ?? undefined }).then(onChange, setError)
  if (!models) return error ? <ErrorText error={error} /> : <Skeleton className="h-24" />
  if (!models.length) return <p className="text-muted-foreground">{t.noModels}</p>
  const shown = models.filter((m) => m.name.toLowerCase().includes(words.toLowerCase())).slice(0, 30)
  const yesNo = (m: Model, k: Ability) => (
    <Pick<boolean | null> size="sm" aria-label={`${m.name}: ${t[k]}`} value={m.fixed?.[k] ?? null} onChange={(v) => correct(m, { [k]: v })}
      items={[{ value: null, label: t.auto + (m.fixed?.[k] == null && m[k] !== null ? ` (${m[k] ? t.yes : t.no})` : '') }, { value: true, label: t.yes }, { value: false, label: t.no }]} />
  )
  const gone = server.default_model && !models.some((m) => m.name === server.default_model) ? [{ value: server.default_model, label: `${server.default_model} (${t.modelGone})` }] : []
  return (
    <div className="flex flex-col gap-4">
      <p className="text-muted-foreground">{t.modelsHint}</p>
      {models.length > 30 && (
        <InputGroup>
          <InputGroupInput type="search" dir={words ? 'auto' : undefined} aria-label={t.searchModels} placeholder={t.searchModels} value={words} onChange={(e) => setWords(e.target.value)} />
          <InputGroupAddon><SearchIcon /></InputGroupAddon>
        </InputGroup>
      )}
      <div className="rounded-lg border">
        <Table>
          <TableHeader><TableRow><TableHead>{t.model}</TableHead><TableHead>{t.contextTitle}</TableHead>{abilities.map((k) => <TableHead key={k} className="first-letter:uppercase">{t[k]}</TableHead>)}</TableRow></TableHeader>
          <TableBody>
            {shown.map((m) => (
              <TableRow key={m.name}>
                <TableCell className="min-w-36 font-medium wrap-anywhere whitespace-normal"><bdi>{m.name}</bdi></TableCell>
                <TableCell>
                  <Input type="number" min={256} dir="ltr" className="w-28" aria-label={`${m.name}: ${t.contextTitle}`} key={m.fixed?.context ?? 'auto'} defaultValue={m.fixed?.context ?? ''} placeholder={m.context ? String(m.context) : t.unknown}
                    onBlur={(e) => { const n = e.target.value === '' ? null : Number(e.target.value); if (n !== (m.fixed?.context ?? null)) correct(m, { context: n }) }} />
                </TableCell>
                {abilities.map((k) => <TableCell key={k}>{yesNo(m, k)}</TableCell>)}
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
      {models.length > 1 && (
        <PickField<string | null> label={t.defaultModel} value={server.default_model || null} onChange={prefer} items={[{ value: null, label: t.letPick }, ...gone, ...models.map((m) => ({ value: m.name, label: m.name }))]} />
      )}
      <ErrorText error={error} />
    </div>
  )
}
