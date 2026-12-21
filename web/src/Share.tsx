import { CheckIcon, CopyIcon, ExternalLinkIcon, InfoIcon, LinkIcon, Share2Icon } from 'lucide-react'
import { useCallback, useEffect, useId, useState } from 'react'
import { call, type Share } from './api'
import { Alert, AlertAction, AlertTitle } from './components/ui/alert'
import { Badge } from './components/ui/badge'
import { Button } from './components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from './components/ui/dialog'
import { Field, FieldGroup, FieldLabel } from './components/ui/field'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from './components/ui/input-group'
import { Spinner } from './components/ui/spinner'
import { copy } from './copy'
import { ErrorText } from './ErrorText'
import { Sure, SwitchField, useWork } from './forms'
import { t } from './i18n'

/** Makes a link to a chat, and shows how many comments came in. */
export function ShareButton({ chat, strangers }: { chat: number; /** The admin allows links for people without an account. */ strangers: boolean }) {
  const [share, setShare] = useState<Share | null>()
  const [open, setOpen] = useState(false)
  const [all, setPublic] = useState(false)
  const [copied, setCopied] = useState(false)
  const [stopping, setStopping] = useState(false)
  const id = useId()
  const work = useWork()
  const take = (s: Share | null) => { setShare(s); if (s) setPublic(s.public) }
  const load = useCallback(() => call<Share | null>('GET', `chats/${chat}/share`).then(take), [chat])
  useEffect(() => { load().catch(() => {}) }, [load]) // the dialog asks again, and shows what went wrong
  const save = (body: { public: boolean; newest?: boolean }) => work.run(async () => take(await call<Share>('POST', `chats/${chat}/share`, body)))
  const everyone = strangers && all
  const url = share ? `${location.origin}/share/${share.id}` : ''
  const press = async () => {
    setCopied(await copy(url))
    setTimeout(() => setCopied(false), 1500)
  }
  return (
    <Dialog open={open} onOpenChange={(o) => { setOpen(o); if (o) void work.run(load) }}>
      <DialogTrigger render={<Button variant="ghost" size="sm" />}>
        <Share2Icon data-icon="inline-start" />{t.share}
        {!!share?.comments && <Badge variant="secondary" aria-label={t.comments(share.comments)}>{share.comments}</Badge>}
      </DialogTrigger>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t.shareTitle}</DialogTitle>
          <DialogDescription>{t.shareHint}</DialogDescription>
        </DialogHeader>
        <FieldGroup>
          {share && (
            <Field>
              <FieldLabel htmlFor={id}>{t.link}</FieldLabel>
              <InputGroup>
                <InputGroupInput id={id} dir="ltr" readOnly value={url} onFocus={(e) => e.target.select()} />
                <InputGroupAddon align="inline-end">
                  <InputGroupButton onClick={() => void press()}>{copied ? <CheckIcon /> : <CopyIcon />}{copied ? t.copied : t.copy}</InputGroupButton>
                </InputGroupAddon>
              </InputGroup>
            </Field>
          )}
          {(strangers || share?.public) && <SwitchField label={t.shareAll} hint={share?.public && !strangers ? t.shareAllOff : t.shareAllHint} checked={all} disabled={work.busy || (!strangers && !all)} onChange={(on) => { setPublic(on); if (share) void save({ public: on }) }} />}
          {share?.newer && (
            <Alert>
              <InfoIcon />
              <AlertTitle>{t.shareNewer}</AlertTitle>
              <AlertAction><Button size="xs" variant="outline" disabled={work.busy} onClick={() => void save({ public: everyone, newest: true })}>{t.shareNewest}</Button></AlertAction>
            </Alert>
          )}
          <ErrorText error={work.error} />
          <div className="flex flex-wrap items-center gap-2">
            {share === undefined ? <Spinner /> : share ? (
              <>
                <Button variant="outline" nativeButton={false} render={<a href={url} target="_blank" rel="noreferrer" />}><ExternalLinkIcon data-icon="inline-start" />{share.comments ? t.comments(share.comments) : t.openShared}</Button>
                <Button variant="destructive" className="ms-auto" onClick={() => setStopping(true)}>{t.stopSharing}</Button>
              </>
            ) : <Button disabled={work.busy} onClick={() => void save({ public: everyone, newest: true })}>{work.busy ? <Spinner data-icon="inline-start" /> : <LinkIcon data-icon="inline-start" />}{t.makeLink}</Button>}
          </div>
        </FieldGroup>
        <Sure open={stopping} onOpenChange={setStopping} title={t.stopSharingSure} hint={t.stopSharingHint} label={t.stopSharing} onDo={async () => { await call('DELETE', `chats/${chat}/share`); setShare(null); setPublic(false) }} />
      </DialogContent>
    </Dialog>
  )
}
