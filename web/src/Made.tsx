import { DownloadIcon, ExternalLinkIcon, ImageIcon, VideoIcon } from 'lucide-react'
import type { Block } from './api'
import { Attachment, AttachmentContent, AttachmentDescription, AttachmentMedia, AttachmentTitle, AttachmentTrigger } from './components/ui/attachment'
import { Progress as ProgressBar } from './components/ui/progress'
import { Skeleton } from './components/ui/skeleton'
import { isHere, sizeText, urlOf, type Meta } from './files'
import { t } from './i18n'
import { IconButton } from './IconButton'
import { resultOf } from './Steps'

const TOOLS = ['make_image', 'edit_image', 'make_video']

/** The pictures and videos that were made among the blocks `from` up to `to`. */
export function MadeHere({ blocks, from, to, live }: { blocks: Block[]; from: number; to: number; live: boolean }) {
  const all = blocks.slice(from, to).flatMap((b, i) => {
    if (b.kind !== 'call' || !TOOLS.includes(String(b.meta.name))) return []
    const result = resultOf(blocks, from + i)
    const made = result?.meta.made as Meta | undefined
    if (made) return [<Made key={i} made={made} />]
    return live && result?.meta.running ? [<Coming key={i} video={b.meta.name === 'make_video'} progress={result.meta.progress as Progress | undefined} />] : []
  })
  return all.length ? <div className="flex flex-wrap items-start gap-3">{all}</div> : null
}

/** How many jobs come first, or which part is done. Neither if the server didn't say. */
export type Progress = { ahead?: number; part?: number }

function Coming({ video, progress }: { video: boolean; progress?: Progress }) {
  const percent = progress?.part === undefined ? null : Math.round(progress.part * 100)
  return (
    <div className={video ? 'relative aspect-video w-96 max-w-full' : 'relative aspect-square w-72 max-w-full'}>
      <Skeleton className="size-full rounded-xl" />
      <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 p-6 text-center text-sm text-muted-foreground">
        {video ? <VideoIcon className="size-6" /> : <ImageIcon className="size-6" />}
        <span className="tabular-nums">{progress?.ahead ? t.madeWaits(progress.ahead) : percent === null ? t.madeStarts : `${percent}%`}</span>
        {percent !== null && <ProgressBar value={percent} aria-label={t.madeProgress} className="w-40 max-w-full" />}
      </div>
    </div>
  )
}

function Made({ made: m }: { made: Meta }) {
  const here = isHere(m)
  const url = urlOf(m)
  const video = /^video\/(mp4|webm)$/.test(m.mime)
  if (!here || (!video && !m.mime.startsWith('image/'))) return (
    <Attachment size="sm">
      <AttachmentMedia>{m.mime.startsWith('video/') ? <VideoIcon /> : <ImageIcon />}</AttachmentMedia>
      <AttachmentContent>
        <AttachmentTitle className="max-w-56"><bdi>{m.name}</bdi></AttachmentTitle>
        <AttachmentDescription>{here ? <bdi>{sizeText(m.size)}</bdi> : t.madeGone}</AttachmentDescription>
      </AttachmentContent>
      {here && <AttachmentTrigger render={<a href={url} download={m.name} aria-label={`${t.download}: ${m.name}`} />} />}
    </Attachment>
  )
  const name = m.name.replace(/\.\w+$/, '')
  // With its sides known, the page doesn't jump when it appears.
  const shared = { src: url, width: m.width, height: m.height, className: 'h-auto max-h-[60svh] w-auto max-w-full rounded-xl border' }
  return (
    <figure className="flex w-fit max-w-full flex-col gap-1">
      {video ? <video controls loop playsInline preload="metadata" aria-label={name} {...shared} /> : <a href={url} target="_blank" rel="noreferrer" aria-label={`${name} ${t.newTab}`}><img alt={name} {...shared} /></a>}
      <figcaption className="flex w-0 min-w-full items-center gap-0.5 text-sm text-muted-foreground">
        <bdi className="min-w-0 flex-1 truncate">{name}</bdi>
        <IconButton label={t.download} hint={t.madeKeep} nativeButton={false} render={<a href={url} download={m.name} />}><DownloadIcon /></IconButton>
        {video && <IconButton label={`${t.openIt} ${t.newTab}`} nativeButton={false} render={<a href={url} target="_blank" rel="noreferrer" />}><ExternalLinkIcon /></IconButton>}
      </figcaption>
    </figure>
  )
}
