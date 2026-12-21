import { useEffect, useId, useRef, useState } from 'react'
import { ApiAdmin, ApiKeys } from './ApiKeys'
import { ApiError, call, type Choice, type Server, type Sso, type User } from './api'
import { EditBanners } from './Banners'
import { codeLook, codeTheme, codeThemes, setCodeTheme, type CodeTheme } from './codeThemes'
import { Field, FieldContent, FieldGroup, FieldTitle } from './components/ui/field'
import { RadioGroup, RadioGroupItem } from './components/ui/radio-group'
import { Skeleton } from './components/ui/skeleton'
import { Fill } from './Steps'
import { Tabs, TabsContent, TabsList, TabsTrigger } from './components/ui/tabs'
import { ErrorText } from './ErrorText'
import { Pick, Section, Submit, SwitchField, TextField, useWork } from './forms'
import { useIsMobile } from './hooks/use-mobile'
import { lang, languages, setLang, t, type Lang } from './i18n'
import { Knowledge } from './Knowledge'
import { Mail } from './Mail'
import { Memories } from './Memory'
import { ModelPicker, useModels } from './ModelPicker'
import { OwnKey } from './OwnKey'
import { ImportChats } from './Import'
import { Groups, Users } from './People'
import { Prompts } from './Prompts'
import { Passkeys, TwoFactor } from './Security'
import { Servers } from './Servers'
import { Connections, SignOn } from './SignOn'
import { setTheme, theme, themes } from './theme'
import { AllowedTools, Tools } from './Tools'

type Props = { /** Where to begin. */ at?: 'account'; user: User; /** To sign in with. */ services: Sso[]; servers: Server[]; onServers: () => void; /** Something about the user may have changed. */ onUser: () => void; onLanguage: () => void; /** Chats were brought in. */ onChats: () => void }

/** Vertical tabs on wide screens, a row on phones. */
function TabPage<K extends string>({ tabs, tab, names, onTab, page }: { tabs: readonly K[]; tab: K; names: Record<K, string>; onTab: (k: K) => void; page: (k: K) => React.ReactNode }) {
  const narrow = useIsMobile()
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <Tabs value={tab} onValueChange={(v) => onTab(v as K)} orientation={narrow ? 'horizontal' : 'vertical'} className="mx-auto w-full max-w-4xl gap-6 p-4 md:p-6">
        <div className="no-scrollbar max-w-full shrink-0 overflow-x-auto md:w-44">
          <TabsList variant="line" className="md:w-full">
            {tabs.map((k) => <TabsTrigger key={k} value={k}>{names[k]}</TabsTrigger>)}
          </TabsList>
        </div>
        {tabs.map((k) => <TabsContent key={k} value={k} className="flex min-w-0 flex-col gap-6">{page(k)}</TabsContent>)}
      </Tabs>
    </div>
  )
}

/** What each user sets for themselves. */
export function Settings({ at, user, services, servers, onServers, onUser, onLanguage, onChats }: Props) {
  const keys = servers.some((s) => s.own_key !== undefined)
  type Tab = 'look' | 'account' | 'keys' | 'memory' | 'prompts' | 'skills' | 'api' | 'import'
  const tabs: Tab[] = ['look', 'account', ...(keys ? ['keys' as const] : []), 'memory', 'prompts', 'skills', 'api', 'import']
  const [tab, setTab] = useState<Tab>(at ?? 'look')
  // A key may have been entered in a chat.
  useEffect(onServers, [onServers])
  const page = (k: Tab) => {
    switch (k) {
      case 'look': return <Look onLanguage={onLanguage} />
      case 'account': return <Account user={user} services={services} onUser={onUser} />
      case 'keys': return (
        <Section title={t.ownKeys}>
          <div className="flex flex-col gap-7">{servers.filter((s) => s.own_key !== undefined).map((s) => <OwnKey key={`${s.id} ${s.own_key}`} server={s} onSaved={onServers} />)}</div>
        </Section>
      )
      case 'memory': return <Memories />
      case 'prompts': return <Prompts admin={user.admin} />
      case 'skills': return <Prompts skills admin={user.admin} />
      case 'api': return <ApiKeys />
      case 'import': return <Section title={t.importChats} hint={t.importHint}><ImportChats onChats={onChats} /></Section>
    }
  }
  return <TabPage tabs={tabs} tab={tabs.includes(tab) ? tab : 'look'} names={t.mineTabs} onTab={setTab} page={page} />
}

/** Where the admin page begins. */
export type AdminAt = 'servers' | 'tools' | 'files' | 'git'

/** What the admin sets for everyone. */
export function Admin({ at, user, servers, onServers, onUser }: { at?: AdminAt; user: User; servers: Server[]; onServers: () => void; onUser: () => void }) {
  const tabs = ['servers', 'tools', 'knowledge', 'users', 'groups', 'signIn', 'chats', 'api', 'storage', 'messages'] as const
  type Tab = (typeof tabs)[number]
  const [tab, setTab] = useState<Tab>(at === 'files' || at === 'git' ? 'storage' : at ?? 'servers')
  const [files, setFiles] = useState(at === 'files' || at === 'git' ? at : undefined)
  const values = useAdminSettings()
  const page = (k: Tab) => {
    switch (k) {
      case 'servers': return <Servers servers={servers} onChange={onServers} />
      case 'tools': return <Tools onUser={onUser} />
      case 'knowledge': return <Knowledge user={user} servers={servers} onUser={onUser} onStorage={() => { setFiles('files'); setTab('storage') }} />
      case 'users': return <Users me={user.id} />
      case 'groups': return <Groups servers={servers} />
      case 'api': return <ApiAdmin />
      default: return values.values ? <AdminPart k={k} values={values.values} show={files} email={user.email} servers={servers} onUser={onUser} /> : values.error ? <ErrorText error={values.error} /> : <Skeleton className="h-48" />
    }
  }
  return <TabPage tabs={tabs} tab={tab} names={t.adminTabs} onTab={(k) => { setTab(k); setFiles(undefined) }} page={page} />
}

export function LanguagePicker({ onChange }: { onChange: () => void }) {
  return <Pick<Lang> aria-label={t.language} value={lang} onChange={(l) => { setLang(l); onChange() }} items={Object.entries(languages).map(([k, label]) => ({ value: k as Lang, label }))} />
}

function Look({ onLanguage }: { onLanguage: () => void }) {
  const [now, setNow] = useState(theme())
  return (
    <>
      <Section title={t.look}>
        <RadioGroup aria-label={t.theme} value={now} onValueChange={(k) => { setTheme(k); setNow(k) }} className="grid grid-cols-2 gap-3 sm:grid-cols-4">
          {themes.map((k) => (
            // Each is drawn in its own colors.
            <label key={k} data-theme={k} className="flex cursor-pointer flex-col gap-3 rounded-lg border bg-background p-3 text-sm text-foreground has-focus-visible:ring-3 has-focus-visible:ring-ring/50 has-data-checked:border-primary has-data-checked:ring-1 has-data-checked:ring-primary">
              <span aria-hidden="true" className="flex items-center gap-1.5"><span className="text-lg font-semibold">Aa</span><span className="ms-auto size-4 rounded-full bg-primary" /><span className="size-4 rounded-full border bg-muted" /></span>
              <span className="flex items-center justify-between gap-2">{t.themes[k]}<RadioGroupItem value={k} /></span>
            </label>
          ))}
        </RadioGroup>
        <CodeThemes />
      </Section>
      <Section title={t.language}><LanguagePicker onChange={onLanguage} /></Section>
      <Section title={t.about}>
        <p className="text-sm text-muted-foreground">{t.aboutText} <Fill text={t.aboutIcons}><a href="https://github.com/vscode-icons/vscode-icons" target="_blank" rel="noreferrer" className="underline underline-offset-2">vscode-icons</a></Fill></p>
      </Section>
    </>
  )
}

/** Signing in: the password, the second step, passkeys and other services. */
function Account({ user, services, onUser }: { user: User; services: Sso[]; onUser: () => void }) {
  const [old, setOld] = useState('')
  const [fresh, setFresh] = useState('')
  const work = useWork()
  const change = work.submit(async () => {
    await call('POST', 'password', { old, new: fresh })
    setOld('')
    setFresh('')
  })
  return (
    <>
      {user.password && <Section title={t.changePassword}>
        <form onSubmit={change}>
          <input type="email" hidden readOnly autoComplete="username" value={user.email} />
          <FieldGroup>
            <TextField label={t.oldPassword} type="password" dir="ltr" autoComplete="current-password" required value={old} onChange={(e) => setOld(e.target.value)} />
            <TextField label={t.newPassword} type="password" dir="ltr" autoComplete="new-password" required minLength={8} value={fresh} onChange={(e) => setFresh(e.target.value)} />
            <Submit work={work} label={t.save} saved />
          </FieldGroup>
        </form>
      </Section>}
      {user.password && <TwoFactor user={user} onUser={onUser} />}
      <Passkeys />
      <Connections user={user} services={services} onUser={onUser} />
      <AllowedTools />
    </>
  )
}

/** The admin's settings, loaded once for the tabs that show them. */
function useAdminSettings() {
  const [values, setValues] = useState<Record<string, string>>()
  const [error, setError] = useState<unknown>()
  useEffect(() => void call<Record<string, string>>('GET', 'settings').then(setValues, setError), [])
  return { values, error }
}

function AdminPart({ k, values, show, email, servers, onUser }: { k: 'signIn' | 'chats' | 'storage' | 'messages'; values: Record<string, string>; /** Begin there. */ show?: 'files' | 'git'; /** Of the admin. */ email: string; servers: Server[]; onUser: () => void }) {
  switch (k) {
    case 'signIn': return <><SignUp values={values} /><SignOn onUser={onUser} /><Mail values={values} email={email} /></>
    case 'chats': return <><Limit values={values} /><Helper values={values} servers={servers} onUser={onUser} /><Links on={values.public_links === '1'} onUser={onUser} /></>
    case 'storage': return <><FileStorage show={show === 'files'} values={values} onUser={onUser} /><GitStorage show={show === 'git'} values={values} onUser={onUser} /></>
    case 'messages': return <><EditBanners value={values.banners!} onSaved={onUser} /><Hook values={values} /></>
  }
}

/** Who may make an account. */
function SignUp({ values: start }: { values: Record<string, string> }) {
  const [values, setValues] = useState<Record<string, string>>({ ...start, sign_up_domains: (start.sign_up_domains ?? '').replaceAll(' ', ', ') })
  const work = useWork()
  const set = (k: string, v: string) => setValues({ ...values, [k]: v })
  // People type commas, spaces or lines between the domains; the server wants them in lower case with single spaces.
  const domains = (values.sign_up_domains ?? '').split(/[\s,;]+/).map((d) => d.trim().toLowerCase().replace(/^@/, '')).filter(Boolean).join(' ')
  const save = work.submit(() => call('POST', 'settings', { sign_up: values.sign_up, verify_email: values.verify_email === '1' ? '1' : '0', sign_up_domains: domains }))
  return (
    <Section title={t.signUp}>
      <form onSubmit={save}>
        <FieldGroup>
          <SwitchField label={t.allowSignUp} checked={values.sign_up === '1'} onChange={(on) => set('sign_up', on ? '1' : '0')} />
          {values.sign_up === '1' && <>
            <SwitchField label={t.verifyEmail} hint={t.verifyEmailHint} checked={values.verify_email === '1'} onChange={(on) => set('verify_email', on ? '1' : '0')} />
            <TextField label={t.signUpDomains} hint={t.signUpDomainsHint} dir="ltr" autoComplete="off" value={values.sign_up_domains ?? ''} placeholder="example.com, example.org" onChange={(e) => set('sign_up_domains', e.target.value)} />
          </>}
          <Submit work={work} label={t.save} saved />
        </FieldGroup>
      </form>
    </Section>
  )
}

/** How many tokens each user may use in a month. */
function Limit({ values }: { values: Record<string, string> }) {
  const [limit, setLimit] = useState(values.token_limit === '0' ? '' : values.token_limit ?? '')
  const work = useWork()
  const save = work.submit(() => call('POST', 'settings', { token_limit: limit || '0' }))
  return (
    <Section title={t.limits}>
      <form onSubmit={save}>
        <FieldGroup>
          <TextField label={t.monthlyLimit} hint={t.limitHint} type="number" min={0} dir="ltr" value={limit} placeholder={t.noLimit} onChange={(e) => setLimit(e.target.value)} />
          <Submit work={work} label={t.save} saved />
        </FieldGroup>
      </form>
    </Section>
  )
}

/** Who can open shared chats. */
function Links({ on, onUser }: { on: boolean; onUser: () => void }) {
  const [open, setOpen] = useState(on)
  const work = useWork()
  const save = work.submit(async () => { await call('POST', 'settings', { public_links: open ? '1' : '0' }); onUser() })
  return (
    <Section title={t.sharing} hint={t.sharingHint}>
      <form onSubmit={save}>
        <FieldGroup>
          <SwitchField label={t.publicLinks} hint={t.publicLinksHint} checked={open} onChange={setOpen} />
          <Submit work={work} label={t.save} saved />
        </FieldGroup>
      </form>
    </Section>
  )
}

/** The LLM for small jobs next to the chats. */
function Helper({ values, servers, onUser }: { values: Record<string, string>; servers: Server[]; onUser: () => void }) {
  const [choice, setChoice] = useState<Choice>({ server_id: Number(values.helper_server) || null, model: values.helper_model || null })
  const [titles, setTitles] = useState(values.titles === '1')
  const [followUps, setFollowUps] = useState(values.follow_ups === '1')
  const [example, setExample] = useState<string>()
  const models = useModels(servers, choice)
  const work = useWork()
  const on = titles || followUps
  const save = work.submit(async () => {
    setExample(undefined)
    if (on && !choice.server_id) throw new ApiError('pick_model')
    await call('POST', 'settings', { helper_server: String(choice.server_id ?? ''), helper_model: choice.model ?? '', titles: titles ? '1' : '0', follow_ups: followUps ? '1' : '0' })
    onUser()
    if (on) setExample((await call<{ title: string }>('POST', 'helper-test')).title)
  })
  return (
    <Section title={t.helper} hint={t.helperHint}>
      <form onSubmit={save}>
        <FieldGroup>
          <SwitchField label={t.autoTitles} checked={titles} onChange={setTitles} />
          <SwitchField label={t.followUps} checked={followUps} onChange={setFollowUps} />
          {on && <Field orientation="horizontal"><FieldContent><FieldTitle>{t.model}</FieldTitle></FieldContent><ModelPicker models={models} choice={choice} onChoose={setChoice} /></Field>}
          <Submit work={work} label={on ? t.saveAndTest : t.save} saved={!on}>{example && <span role="status" className="text-sm text-muted-foreground">{t.titleWorks} <bdi className="text-foreground">{example}</bdi></span>}</Submit>
        </FieldGroup>
      </form>
    </Section>
  )
}

/** Messages for admins, in their chat app. */
function Hook({ values }: { values: Record<string, string> }) {
  const kinds = ['account', 'limit', 'server'] as const
  // The address is often a secret, so it never comes back from the server.
  const [kept, setKept] = useState(Boolean(values.has_hook_url))
  const [on, setOn] = useState(kept)
  const [url, setUrl] = useState('')
  const [about, setAbout] = useState<string[]>(values.hook_about ? values.hook_about.split(',') : [...kinds])
  const [works, setWorks] = useState(false)
  const work = useWork()
  const save = work.submit(async () => {
    setWorks(false)
    await call('POST', 'settings', on ? { hook_about: about.join(), ...(url && { hook_url: url.trim() }) } : { hook_url: '', hook_about: '' })
    setKept(on)
    setUrl('')
    if (on) { await call('POST', 'hook-test'); setWorks(true) }
  })
  return (
    <Section title={t.hook} hint={t.hookHint}>
      <form onSubmit={save}>
        <FieldGroup>
          <SwitchField label={t.hookOn} checked={on} onChange={(o) => { setOn(o); setWorks(false) }} />
          {on && <>
            <TextField label={t.address} hint={t.hookAddress} dir="ltr" autoComplete="off" required={!kept} value={url} placeholder={kept ? t.keep : 'https://hooks.example.com/…'} onChange={(e) => setUrl(e.target.value)} />
            {kinds.map((k) => <SwitchField key={k} label={t.hookAbout[k]} checked={about.includes(k)} onChange={(o) => setAbout(kinds.filter((x) => (x === k ? o : about.includes(x))))} />)}
          </>}
          <Submit work={work} label={on ? t.saveAndTest : t.save} busyLabel={t.testing} saved={!on}>{works && <span role="status" className="text-sm text-muted-foreground">{t.hookWorks}</span>}</Submit>
        </FieldGroup>
      </form>
    </Section>
  )
}

/** The colors of code, each on the same two lines of code. */
function CodeThemes() {
  const [now, setNow] = useState(codeTheme())
  const id = useId()
  return (
    <div className="mt-6 flex flex-col gap-3">
      <p id={id} className="text-sm font-medium">{t.codeColors}</p>
      <RadioGroup aria-labelledby={id} value={now} onValueChange={(k) => { setCodeTheme(k as CodeTheme); setNow(k as CodeTheme) }} className="grid gap-3 sm:grid-cols-2 md:grid-cols-3">
        {(['theme', ...Object.keys(codeThemes)] as CodeTheme[]).map((k) => (
          <label key={k} {...codeLook(k)} className="flex min-w-0 cursor-pointer flex-col gap-3 rounded-lg border bg-background p-3 text-sm text-foreground has-focus-visible:ring-3 has-focus-visible:ring-ring/50 has-data-checked:border-primary has-data-checked:ring-1 has-data-checked:ring-primary">
            <code aria-hidden="true" dir="ltr" className="overflow-hidden font-mono text-xs leading-relaxed whitespace-pre">
              <span className="hljs-comment">// hello</span>{'\n'}<span className="hljs-keyword">const</span> <span className="hljs-variable">n</span> <span className="hljs-operator">=</span> <span className="hljs-title">len</span>(<span className="hljs-string">"hi"</span>) <span className="hljs-operator">+</span> <span className="hljs-number">42</span>
            </code>
            <span className="flex items-center justify-between gap-2">{k === 'theme' ? t.codeLikeTheme : codeThemes[k].name}<RadioGroupItem value={k} /></span>
          </label>
        ))}
      </RadioGroup>
    </div>
  )
}

/** Brings a form into view. */
function useShown(show: boolean) {
  const form = useRef<HTMLFormElement>(null)
  useEffect(() => {
    if (!show) return
    form.current!.scrollIntoView({ block: 'center' })
    form.current!.querySelector<HTMLElement>('[role=switch]')?.focus({ preventScroll: true })
  }, [show])
  return form
}

/** Where the files of projects and knowledge bases are kept. */
function FileStorage({ show, values, onUser }: { show: boolean; values: Record<string, string>; onUser: () => void }) {
  const [on, setOn] = useState(values.files === '1')
  const [path, setPath] = useState(values.files_path || values.files_suggested!)
  const [max, setMax] = useState(values.files_max_mb!)
  const [each, setEach] = useState(values.files_user_mb!)
  const work = useWork()
  const save = work.submit(async () => {
    await call('POST', 'settings', on ? { files: '1', files_path: path, files_max_mb: max, files_user_mb: each || '0' } : { files: '0' })
    onUser()
  })
  const form = useShown(show)
  return (
    <Section title={t.fileStorage} hint={t.fileStorageHint}>
      <form ref={form} onSubmit={save}>
        <FieldGroup>
          <SwitchField label={t.letUpload} checked={on} onChange={setOn} />
          {on && <>
            <TextField label={t.filesFolder} hint={t.filesFolderHint} dir="ltr" required value={path} onChange={(e) => setPath(e.target.value)} />
            <TextField label={t.filesMax} type="number" min={1} max={2000} required dir="ltr" value={max} onChange={(e) => setMax(e.target.value)} />
            <TextField label={t.filesEach} type="number" min={0} dir="ltr" value={each === '0' ? '' : each} placeholder={t.noLimit} onChange={(e) => setEach(e.target.value)} />
          </>}
          <Submit work={work} label={t.save} saved />
        </FieldGroup>
      </form>
    </Section>
  )
}

/** Git repositories in projects. */
function GitStorage({ show, values, onUser }: { show: boolean; values: Record<string, string>; onUser: () => void }) {
  const [on, setOn] = useState(values.git === '1')
  const [path, setPath] = useState(values.git_path || values.git_suggested!)
  const [max, setMax] = useState(values.git_mb!)
  const [each, setEach] = useState(values.git_user_mb!)
  const [local, setLocal] = useState(values.git_local === '1')
  const [version, setVersion] = useState<string>()
  const work = useWork()
  const form = useShown(show)
  const save = work.submit(async () => {
    setVersion(undefined)
    await call('POST', 'settings', on ? { git: '1', git_path: path, git_mb: max, git_user_mb: each || '0', git_local: local ? '1' : '0' } : { git: '0' })
    // Where git doesn't work, nobody should be offered it.
    if (on) try { setVersion((await call<{ version: string }>('POST', 'git-test')).version) } catch (e) { await call('POST', 'settings', { git: '0' }); throw e } finally { onUser() }
    else onUser()
  })
  return (
    <Section title={t.git} hint={t.gitHint}>
      <form ref={form} onSubmit={save}>
        <FieldGroup>
          <SwitchField label={t.gitOn} checked={on} onChange={(o) => { setOn(o); setVersion(undefined) }} />
          {on && <>
            <TextField label={t.filesFolder} hint={t.filesFolderHint} dir="ltr" required value={path} onChange={(e) => setPath(e.target.value)} />
            <TextField label={t.gitMax} type="number" min={1} max={1048576} required dir="ltr" value={max} onChange={(e) => setMax(e.target.value)} />
            <TextField label={t.filesEach} type="number" min={0} dir="ltr" value={each === '0' ? '' : each} placeholder={t.noLimit} onChange={(e) => setEach(e.target.value)} />
            <SwitchField label={t.gitLocal} hint={t.gitLocalHint} checked={local} onChange={setLocal} />
          </>}
          <Submit work={work} label={on ? t.saveAndTest : t.save} busyLabel={t.testing} saved={!on}>{version && <span role="status" className="text-sm text-muted-foreground">{t.gitWorks.replace('{v}', version)}</span>}</Submit>
        </FieldGroup>
      </form>
    </Section>
  )
}
