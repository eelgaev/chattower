import { CheckIcon, CopyIcon, DownloadIcon, FingerprintIcon } from 'lucide-react'
import { useCallback, useEffect, useMemo, useState } from 'react'
import { call, type Passkey, type User } from './api'
import { Badge } from './components/ui/badge'
import { Button } from './components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './components/ui/dialog'
import { FieldGroup } from './components/ui/field'
import { copy } from './copy'
import { ErrorText } from './ErrorText'
import { Add, CopyField, Delete, Row, Rows, Section, Submit, TextField, useWork } from './forms'
import { lang, t } from './i18n'
import { canPasskey, makePasskey } from './passkeys'
import { qrPath } from './qr'

/** A code from an authenticator app after the password. */
export function TwoFactor({ user, onUser }: { user: User; onUser: () => void }) {
  const [setup, setSetup] = useState<{ secret: string; uri: string }>()
  const [codes, setCodes] = useState<string[]>()
  const [asking, setAsking] = useState<'codes' | 'off'>()
  const work = useWork()
  const begin = () => void work.run(async () => setSetup(await call<{ secret: string; uri: string }>('POST', 'two-factor/new', {})))
  return (
    <Section title={t.twoFactor} hint={t.twoFactorHint} action={user.two_factor && <Badge variant="secondary">{t.isOn}</Badge>}>
      <FieldGroup>
        {codes ? <BackupCodes codes={codes} onDone={() => setCodes(undefined)} />
          : setup ? <TwoFactorSetup {...setup} onCancel={() => setSetup(undefined)} onDone={(c) => { setSetup(undefined); setCodes(c); onUser() }} />
          : user.two_factor ? <>
            <p className="text-sm text-muted-foreground">{t.codesLeft(user.backup_codes)}</p>
            <div className="flex flex-wrap gap-2">
              <Button variant="outline" onClick={() => setAsking('codes')}>{t.newCodes}</Button>
              <Button variant="outline" onClick={() => setAsking('off')}>{t.turnOff}</Button>
            </div>
          </>
          : <>
            <ErrorText error={work.error} />
            <div><Button disabled={work.busy} onClick={begin}>{t.turnOn}</Button></div>
          </>}
      </FieldGroup>
      <CodeDialog open={asking === 'codes'} title={t.newCodes} hint={t.newCodesHint} label={t.newCodes} onClose={() => setAsking(undefined)}
        onCode={async (code) => { const r = await call<{ codes: string[] }>('POST', 'two-factor/codes', { code }); setCodes(r.codes); onUser() }} />
      <CodeDialog open={asking === 'off'} title={t.turnOffTitle} hint={t.turnOffHint} label={t.turnOff} destructive onClose={() => setAsking(undefined)}
        onCode={async (code) => { await call('POST', 'two-factor/off', { code }); onUser() }} />
    </Section>
  )
}

function TwoFactorSetup({ secret, uri, onCancel, onDone }: { secret: string; uri: string; onCancel: () => void; onDone: (codes: string[]) => void }) {
  const [code, setCode] = useState('')
  const work = useWork()
  const picture = useMemo(() => qrPath(uri), [uri])
  const confirm = work.submit(async () => onDone((await call<{ codes: string[] }>('POST', 'two-factor', { code: code.replace(/\s+/g, '') })).codes))
  return (
    <form onSubmit={confirm}>
      <FieldGroup>
        <p className="text-sm">{t.scanCode}</p>
        {/* Dark on white in every theme, so that cameras can read it. */}
        <svg role="img" aria-label={t.qrCode} viewBox={`0 0 ${picture.size} ${picture.size}`} shapeRendering="crispEdges" className="size-56 self-center rounded-md bg-white sm:self-start">
          <path d={picture.path} fill="#000" />
        </svg>
        <CopyField label={t.setupKey} hint={<>{t.setupKeyHint} <a href={uri} className="underline underline-offset-2">{t.openInApp}</a></>} value={secret.match(/.{1,4}/g)?.join(' ') ?? secret} copied={secret} />
        <TextField label={t.signInCode} hint={t.firstCodeHint} dir="ltr" inputMode="numeric" autoComplete="one-time-code" required maxLength={10} value={code} onChange={(e) => setCode(e.target.value)} />
        <Submit work={work} label={t.turnOn}><Button type="button" variant="ghost" onClick={onCancel}>{t.cancel}</Button></Submit>
      </FieldGroup>
    </form>
  )
}

/** The backup codes, shown only once. */
function BackupCodes({ codes, onDone }: { codes: string[]; onDone: () => void }) {
  const [copied, setCopied] = useState(false)
  const text = codes.join('\n') + '\n'
  const press = async () => { setCopied(await copy(text)); setTimeout(() => setCopied(false), 2000) }
  const save = () => {
    const a = document.createElement('a')
    a.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' }))
    a.download = `ChatTower backup codes.txt`
    a.click()
    setTimeout(() => URL.revokeObjectURL(a.href), 60_000)
  }
  return (
    <>
      <p className="text-sm font-medium">{t.backupCodes}</p>
      <ul dir="ltr" className="grid grid-cols-2 gap-x-6 gap-y-1 rounded-lg border bg-muted/50 p-4 font-mono text-sm sm:w-fit">
        {codes.map((c) => <li key={c}>{c}</li>)}
      </ul>
      <p className="text-sm text-muted-foreground">{t.backupCodesHint}</p>
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" onClick={() => void press()}>{copied ? <CheckIcon data-icon="inline-start" /> : <CopyIcon data-icon="inline-start" />}{copied ? t.copied : t.copy}</Button>
        <Button variant="outline" onClick={save}><DownloadIcon data-icon="inline-start" />{t.download}</Button>
        <Button onClick={onDone}>{t.done}</Button>
      </div>
    </>
  )
}

/** Asks for a code of the authenticator app, or a backup code, before a change. */
function CodeDialog({ open, title, hint, label, destructive, onClose, onCode }: { open: boolean; title: string; hint: string; label: string; destructive?: boolean; onClose: () => void; onCode: (code: string) => Promise<unknown> }) {
  const [code, setCode] = useState('')
  const work = useWork()
  const close = () => { onClose(); setCode(''); work.setError(undefined) }
  const go = work.submit(async () => { await onCode(code.replace(/\s+/g, '')); close() })
  return (
    <Dialog open={open} onOpenChange={(o) => { if (!o) close() }}>
      <DialogContent className="p-6">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{hint}</DialogDescription>
        </DialogHeader>
        <form onSubmit={go}>
          <FieldGroup>
            <TextField label={t.signInCode} hint={t.signInCodeHint} dir="ltr" autoComplete="one-time-code" autoCapitalize="off" spellCheck={false} required autoFocus maxLength={30} value={code} onChange={(e) => setCode(e.target.value)} />
            <ErrorText error={work.error} />
            <div className="flex flex-wrap justify-end gap-2">
              <Button type="button" variant="outline" onClick={close}>{t.cancel}</Button>
              <Button type="submit" variant={destructive ? 'destructive' : 'default'} disabled={work.busy}>{label}</Button>
            </div>
          </FieldGroup>
        </form>
      </DialogContent>
    </Dialog>
  )
}

const day = (seconds: number) => new Intl.DateTimeFormat(lang, { dateStyle: 'medium' }).format(seconds * 1000)

/** Passkeys to sign in without a password. */
export function Passkeys() {
  const [keys, setKeys] = useState<Passkey[]>()
  const [error, setError] = useState<unknown>()
  const load = useCallback(() => void call<Passkey[]>('GET', 'passkeys').then(setKeys, setError), [])
  useEffect(load, [load])
  const can = canPasskey()
  if (!can && !keys?.length && !error) return null
  return (
    <Section title={t.passkeys} hint={t.passkeysHint} action={can && <Add title={t.addPasskey}>{(close) => <NewPasskey onDone={() => { close(); load() }} />}</Add>}>
      <ErrorText error={error} />
      {!can && <p className="text-sm text-muted-foreground">{t.passkeysSecure}</p>}
      {keys?.length === 0 && <p className="text-sm text-muted-foreground">{t.noPasskeys}</p>}
      {!!keys?.length && (
        <Rows>
          {keys.map((k) => (
            <Row key={k.id} icon={<FingerprintIcon className="size-4 shrink-0 text-muted-foreground" />} title={<bdi>{k.name}</bdi>} hint={`${t.added.replace('{d}', day(k.created))} · ${k.used ? t.lastUsed.replace('{d}', day(k.used)) : t.neverUsed}`}>
              <PasskeyForm passkey={k} onChange={load} />
            </Row>
          ))}
        </Rows>
      )}
    </Section>
  )
}

function NewPasskey({ onDone }: { onDone: () => void }) {
  const [name, setName] = useState(t.passkey)
  const work = useWork()
  const make = work.submit(async () => {
    const { publicKey } = await call<{ publicKey: Parameters<typeof makePasskey>[0] }>('POST', 'passkeys/options', {})
    const made = await makePasskey(publicKey)
    if (!made) return
    await call('POST', 'passkeys', { name: name.trim(), ...made })
    onDone()
  })
  return (
    <form onSubmit={make}>
      <FieldGroup>
        <TextField label={t.name} hint={t.passkeyName} dir="auto" required maxLength={60} value={name} onChange={(e) => setName(e.target.value)} />
        <Submit work={work} label={t.addPasskey} />
      </FieldGroup>
    </form>
  )
}

function PasskeyForm({ passkey, onChange }: { passkey: Passkey; onChange: () => void }) {
  const [name, setName] = useState(passkey.name)
  const work = useWork()
  return (
    <form onSubmit={work.submit(async () => { await call('POST', `passkeys/${passkey.id}`, { name: name.trim() }); onChange() })}>
      <FieldGroup>
        <TextField label={t.name} dir="auto" required maxLength={60} value={name} onChange={(e) => setName(e.target.value)} />
        <Submit work={work} label={t.save} saved>
          <Delete name={passkey.name} hint={t.passkeyGone} className="ms-auto" onDelete={async () => { await call('DELETE', `passkeys/${passkey.id}`); onChange() }} />
        </Submit>
      </FieldGroup>
    </form>
  )
}
