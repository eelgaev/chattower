import { CheckIcon, CircleAlertIcon, FingerprintIcon, XIcon } from 'lucide-react'
import { useEffect, useState } from 'react'
import { ApiError, call, type Status } from './api'
import { Alert, AlertAction, AlertDescription } from './components/ui/alert'
import { Button } from './components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from './components/ui/card'
import { FieldGroup, FieldSeparator } from './components/ui/field'
import { Spinner } from './components/ui/spinner'
import { ErrorText, textOfError } from './ErrorText'
import { TextField, useWork } from './forms'
import { t } from './i18n'
import { IconButton } from './IconButton'
import { Logo } from './Logo'
import { canPasskey, passkeyFor } from './passkeys'
import { LanguagePicker } from './Settings'
import { goTo } from './SignOn'

/** A link from an email, to choose a new password or to confirm an address. It is taken out of the address at once. */
export const mailed: { reset?: string; verify?: string } = (() => {
  const m = /^#(reset|verify)=(.+)$/.exec(location.hash)
  if (!m) return {}
  history.replaceState(null, '', location.pathname + location.search)
  return { [m[1]!]: decodeURIComponent(m[2]!) }
})()

let verifying: Promise<unknown> | undefined
/** Confirms the address of the link. Only asks the server once. */
const verify = () => (verifying ??= call('POST', 'verify', { token: mailed.verify }))

type Step = 'password' | 'join' | 'second' | 'forgot' | 'reset'

/** The page for who is signed out. `reset` is the token of a link to choose a new password, `problem` how signing in at another service went wrong. */
export function SignIn({ status, reset, problem, onDone, onLanguage }: { status: Status; reset?: string; problem?: string | null; onDone: () => void; onLanguage: () => void }) {
  const [step, setStep] = useState<Step>(reset ? 'reset' : 'password')
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [code, setCode] = useState('')
  const [second, setSecond] = useState<{ token: string; passkeys: boolean }>()
  const [notice, setNotice] = useState<string>()
  const work = useWork()
  const elsewhere = useWork()
  useEffect(() => { if (mailed.verify) verify().then(() => setNotice(t.confirmedSignIn), work.setError) }, [])
  const go = (s: Step) => { setStep(s); setNotice(undefined); work.setError(undefined); elsewhere.setError(undefined) }
  const done = (s: Step, text: string) => { setStep(s); setNotice(text) }
  const fresh = status.setup || step === 'join'

  const signIn = work.submit(async () => {
    setNotice(undefined)
    const r = await call<{ second?: string; passkeys?: boolean; verify?: boolean }>('POST', status.setup ? 'setup' : step === 'join' ? 'signup' : 'login', { email, password })
    if (r.second) { setSecond({ token: r.second, passkeys: !!r.passkeys }); setCode(''); setStep('second') }
    else if (r.verify) { setPassword(''); done('password', t.verifySent) }
    else onDone()
  })
  const finish = async (body: object) => {
    try {
      await call('POST', 'second', { token: second!.token, ...body })
      onDone()
    } catch (e) {
      // The step is over, so the password has to be entered again.
      if (e instanceof ApiError && e.code === 'second_again') { setSecond(undefined); setStep('password') }
      throw e
    }
  }
  const check = work.submit(() => finish({ code: code.replace(/\s+/g, '') }))
  const secondPasskey = () => void work.run(async () => { const a = await passkeyFor('second/options', { token: second!.token }); if (a) await finish({ passkey: a }) })
  const passkey = () => void elsewhere.run(async () => { const a = await passkeyFor('passkey/options', {}); if (a) { await call('POST', 'passkey', a); onDone() } })
  const forgot = work.submit(async () => { await call('POST', 'forgot', { email: email.trim() }); done('password', t.forgotSent) })
  const choose = work.submit(async () => {
    await call('POST', 'reset', { token: reset, password })
    setPassword('')
    done('password', t.passwordChanged)
    onDone()
  })

  const signing = step === 'password' || step === 'join'
  const keys = step === 'password' && !status.setup && canPasskey()
  const busy = work.busy && <Spinner data-icon="inline-start" />
  const back = <Button type="button" variant="link" onClick={() => go('password')}>{t.backToSignIn}</Button>
  return (
    <main className="flex min-h-svh flex-col items-center justify-center gap-6 bg-sidebar p-6">
      <div className="flex items-center gap-2 text-lg font-semibold"><Logo className="size-8" /><bdi>ChatTower</bdi></div>
      <Card className="w-full max-w-sm">
        <CardHeader className="text-center">
          <CardTitle role="heading" aria-level={1} className="text-xl">{status.setup ? t.setupTitle : step === 'join' ? t.create : step === 'second' ? t.secondTitle : step === 'forgot' ? t.forgotTitle : step === 'reset' ? t.newPasswordTitle : t.signIn}</CardTitle>
          {(status.setup || step === 'second' || step === 'forgot') && <CardDescription>{status.setup ? t.setupHint : step === 'second' ? t.secondHint : t.forgotHint}</CardDescription>}
        </CardHeader>
        <CardContent className="flex flex-col gap-6">
          {notice && <Alert role="status"><CheckIcon /><AlertDescription className="text-foreground">{notice}</AlertDescription></Alert>}
          {signing && !status.setup && (status.sso.length > 0 || keys) && <>
            <div className="flex flex-col gap-2">
              <ErrorText error={elsewhere.error ?? (problem && new ApiError(problem))} />
              {keys && <Button variant="outline" disabled={elsewhere.busy} onClick={passkey}>{elsewhere.busy ? <Spinner data-icon="inline-start" /> : <FingerprintIcon data-icon="inline-start" />}{t.passkeySignIn}</Button>}
              {status.sso.map((s) => <Button key={s.id} variant="outline" disabled={elsewhere.busy} onClick={() => void elsewhere.run(() => goTo(s))}><bdi>{t.continueWith.replace('{name}', () => s.name)}</bdi></Button>)}
            </div>
            <FieldSeparator>{t.or}</FieldSeparator>
          </>}
          {signing && (
            <form onSubmit={signIn}>
              <FieldGroup>
                <TextField label={t.email} type="email" dir="ltr" autoComplete="username" required autoFocus value={email} onChange={(e) => setEmail(e.target.value)} />
                <TextField label={t.password} type="password" dir="ltr" autoComplete={fresh ? 'new-password' : 'current-password'} required minLength={fresh ? 8 : undefined} value={password} onChange={(e) => setPassword(e.target.value)} />
                <ErrorText error={work.error} />
                <Button type="submit" disabled={work.busy}>{busy}{fresh ? t.create : t.signIn}</Button>
                {(step === 'password' && status.forgot && !status.setup) || (status.sign_up && !status.setup) ? (
                  <div className="flex flex-wrap justify-center gap-x-2">
                    {step === 'password' && status.forgot && !status.setup && <Button type="button" variant="link" onClick={() => go('forgot')}>{t.forgotPassword}</Button>}
                    {status.sign_up && !status.setup && <Button type="button" variant="link" onClick={() => go(step === 'join' ? 'password' : 'join')}>{step === 'join' ? t.haveAccount : t.create}</Button>}
                  </div>
                ) : null}
              </FieldGroup>
            </form>
          )}
          {step === 'second' && (
            <form onSubmit={check}>
              <FieldGroup>
                <TextField label={t.signInCode} hint={t.signInCodeHint} dir="ltr" autoComplete="one-time-code" autoCapitalize="off" spellCheck={false} required autoFocus maxLength={30} value={code} onChange={(e) => setCode(e.target.value)} />
                <ErrorText error={work.error} />
                <Button type="submit" disabled={work.busy}>{busy}{t.signIn}</Button>
                {second?.passkeys && canPasskey() && <Button type="button" variant="outline" disabled={work.busy} onClick={secondPasskey}><FingerprintIcon data-icon="inline-start" />{t.usePasskey}</Button>}
                {back}
              </FieldGroup>
            </form>
          )}
          {step === 'forgot' && (
            <form onSubmit={forgot}>
              <FieldGroup>
                <TextField label={t.email} type="email" dir="ltr" autoComplete="username" required autoFocus value={email} onChange={(e) => setEmail(e.target.value)} />
                <ErrorText error={work.error} />
                <Button type="submit" disabled={work.busy}>{busy}{t.sendLink}</Button>
                {back}
              </FieldGroup>
            </form>
          )}
          {step === 'reset' && (
            <form onSubmit={choose}>
              <FieldGroup>
                <TextField label={t.newPassword} type="password" dir="ltr" autoComplete="new-password" required minLength={8} autoFocus value={password} onChange={(e) => setPassword(e.target.value)} />
                <ErrorText error={work.error} />
                <Button type="submit" disabled={work.busy}>{busy}{t.save}</Button>
                {status.forgot && work.error instanceof ApiError && work.error.code === 'link_expired' && <Button type="button" variant="outline" onClick={() => go('forgot')}>{t.newLink}</Button>}
                {back}
              </FieldGroup>
            </form>
          )}
        </CardContent>
      </Card>
      <LanguagePicker onChange={onLanguage} />
    </main>
  )
}

/** For who is signed in already when they open the link to confirm their address. */
export function Confirmed() {
  const [result, setResult] = useState<{ error?: unknown }>()
  useEffect(() => { if (mailed.verify) verify().then(() => setResult({}), (error) => setResult({ error: error ?? new ApiError('internal') })) }, [])
  if (!result) return null
  return (
    <div className="mx-auto w-full max-w-3xl px-4 pb-2">
      <Alert role={result.error ? 'alert' : 'status'} variant={result.error ? 'destructive' : 'default'} className="pe-10">
        {result.error ? <CircleAlertIcon /> : <CheckIcon />}
        <AlertDescription className={result.error ? undefined : 'text-foreground'}>{result.error ? textOfError(result.error) : t.confirmed}</AlertDescription>
        <AlertAction className="top-1 end-1"><IconButton label={t.close} onClick={() => setResult(undefined)}><XIcon /></IconButton></AlertAction>
      </Alert>
    </div>
  )
}
