import { AudioLinesIcon, FileTextIcon, FileWarningIcon, VideoIcon, XIcon } from 'lucide-react'
import { type Block } from './api'
import { Attachment, AttachmentAction, AttachmentActions, AttachmentContent, AttachmentDescription, AttachmentGroup, AttachmentMedia, AttachmentTitle, AttachmentTrigger } from './components/ui/attachment'
import { InputGroupAddon } from './components/ui/input-group'
import { Spinner } from './components/ui/spinner'
import { textOfError } from './ErrorText'
import { isHere, metaOf, sizeText, urlOf, type Meta } from './files'
import { t } from './i18n'

/** A file in the message that is being written. */
export type Draft = { key: number; name: string; meta?: Meta; error?: unknown }

function Media({ meta, error }: { meta?: Meta; error?: unknown }) {
  if (meta?.mime.startsWith('image/') && isHere(meta)) return <AttachmentMedia variant="image"><img src={urlOf(meta)} alt="" loading="lazy" /></AttachmentMedia>
  return <AttachmentMedia>{error ? <FileWarningIcon /> : !meta ? <Spinner /> : meta.mime.startsWith('audio/') ? <AudioLinesIcon /> : meta.mime.startsWith('video/') ? <VideoIcon /> : <FileTextIcon />}</AttachmentMedia>
}

export function Drafts({ files, onRemove }: { files: Draft[]; onRemove: (key: number) => void }) {
  if (!files.length) return null
  return (
    <InputGroupAddon align="block-start" className="flex-wrap" role="list" aria-label={t.attach}>
      {files.map((f) => (
        <Attachment key={f.key} size="sm" role="listitem" state={f.error ? 'error' : f.meta ? 'done' : 'uploading'}>
          <Media meta={f.meta} error={f.error} />
          <AttachmentContent>
            <AttachmentTitle className="max-w-48"><bdi>{f.name}</bdi></AttachmentTitle>
            {f.error
              ? <AttachmentDescription role="alert" className="max-w-64 whitespace-normal">{textOfError(f.error)}</AttachmentDescription>
              : <AttachmentDescription>{f.meta ? <bdi>{sizeText(f.meta.size)}</bdi> : t.uploading}</AttachmentDescription>}
          </AttachmentContent>
          <AttachmentActions>
            <AttachmentAction aria-label={t.removeFile + ' ' + f.name} onClick={() => onRemove(f.key)}><XIcon /></AttachmentAction>
          </AttachmentActions>
        </Attachment>
      ))}
    </InputGroupAddon>
  )
}

function Player({ file: f }: { file: Meta }) {
  return (
    <figure className="flex w-80 max-w-full shrink-0 flex-col gap-1">
      {f.mime.startsWith('audio/')
        ? <audio controls preload="metadata" src={urlOf(f)} aria-label={f.name} className="w-full" />
        : <video controls playsInline preload="metadata" src={urlOf(f)} width={f.width} height={f.height} aria-label={f.name} className="h-auto max-h-80 w-full rounded-xl border bg-black object-contain" />}
      <figcaption className="truncate text-xs text-muted-foreground"><bdi>{f.name}</bdi> · <bdi>{sizeText(f.size)}</bdi></figcaption>
    </figure>
  )
}

export function Sent({ blocks }: { blocks: Block[] }) {
  const all = blocks.filter((b) => b.kind === 'file').map(metaOf)
  if (!all.length) return null
  return (
    <AttachmentGroup className="max-w-full items-end">
      {all.map((f) => {
        // After a reload, only the name is left.
        const here = isHere(f)
        const picture = here && f.mime.startsWith('image/')
        if (here && /^(audio|video)\//.test(f.mime)) return <Player key={f.id} file={f} />
        return (
          <Attachment key={f.id} size={picture ? 'default' : 'sm'} orientation={picture ? 'vertical' : 'horizontal'} className={picture ? 'w-40' : undefined}>
            <Media meta={f} />
            {!picture && (
              <AttachmentContent>
                <AttachmentTitle className="max-w-56"><bdi>{f.name}</bdi></AttachmentTitle>
                <AttachmentDescription>{here ? <bdi>{sizeText(f.size)}</bdi> : t.notHere}</AttachmentDescription>
              </AttachmentContent>
            )}
            {here && <AttachmentTrigger render={picture ? <a href={urlOf(f)} target="_blank" rel="noreferrer" aria-label={`${f.name} ${t.newTab}`} /> : <a href={urlOf(f)} download={f.name} aria-label={f.name} />} />}
          </Attachment>
        )
      })}
    </AttachmentGroup>
  )
}
