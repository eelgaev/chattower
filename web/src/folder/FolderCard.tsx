import { FolderOpenIcon } from 'lucide-react'
import { useRef, useState } from 'react'
import { Button } from '../components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '../components/ui/card'
import { ErrorText } from '../ErrorText'
import { Sure, useWork } from '../forms'
import { t } from '../i18n'
import { Fill } from '../Steps'
import { canWrite, lent } from './disk'
import { choose, connect, leave, reopen, useFolder } from './workspace'

/** Opens a folder of the user's computer for a project. */
export function FolderCard({ id }: { /** Under which the folder is remembered. */ id: string }) {
  const { space, before } = useFolder(id)
  const work = useWork()
  const [leaving, setLeaving] = useState(false)
  const chooser = useRef<HTMLInputElement>(null)
  const pick = () => { if (canWrite()) void work.run(() => choose(id)); else chooser.current!.click() }
  return (
    <Card size="sm" className="@2xl:col-span-2">
      <CardHeader><CardTitle role="heading" aria-level={3}>{t.folder}</CardTitle></CardHeader>
      <CardContent className="flex flex-col gap-3">
        <p className="text-sm text-muted-foreground">{space ? <Fill text={t.folderIs}>{space.disk.name}</Fill> : t.folderHint}</p>
        {!canWrite() && <p className="text-sm text-muted-foreground">{t.folderLent}</p>}
        <input ref={chooser} type="file" hidden {...{ webkitdirectory: '' }} onChange={(e) => { const files = [...e.target.files!]; e.target.value = ''; if (files.length) connect(id, lent(files)) }} />
        <div className="flex flex-wrap gap-2">
          {space ? <Button size="sm" variant="outline" onClick={() => { if (space.pending) setLeaving(true); else void leave(id) }}>{t.folderLeave}</Button> : <>
            {before && <Button size="sm" disabled={work.busy} onClick={() => void work.run(() => reopen(id))}><FolderOpenIcon data-icon="inline-start" /><Fill text={t.folderAgain}>{before}</Fill></Button>}
            <Button size="sm" variant="outline" disabled={work.busy} onClick={pick}>{!before && <FolderOpenIcon data-icon="inline-start" />}{before ? t.folderOther : t.folderChoose}</Button>
          </>}
        </div>
        <ErrorText error={work.error} />
        <Sure open={leaving} onOpenChange={setLeaving} title={t.folderLeaveSure} hint={t.folderLeaveHint} label={t.folderLeave} onDo={() => leave(id)} />
      </CardContent>
    </Card>
  )
}
