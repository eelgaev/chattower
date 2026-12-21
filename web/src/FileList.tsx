import { DownloadIcon, FileTextIcon, FileWarningIcon, Trash2Icon, XIcon } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { call, type ProjectFile } from './api'
import { Button } from './components/ui/button'
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemMedia, ItemTitle } from './components/ui/item'
import { Spinner } from './components/ui/spinner'
import { textOfError } from './ErrorText'
import { sizeText, store } from './files'
import { Sure, sureOf } from './forms'
import { t } from './i18n'
import { IconButton } from './IconButton'

type Upload = { key: number; name: string; error?: unknown }

/** Uploads to one place, like `projects/3`, one after the other. They go on when the user opens another page meanwhile. */
export function useUploads(place: string, largest: number, onStored: () => Promise<unknown>) {
  const [uploads, setUploads] = useState<Upload[]>([])
  const keys = useRef(0)
  const tail = useRef(Promise.resolve())
  const on = useRef(true)
  useEffect(() => { on.current = true; return () => { on.current = false } }, [])
  const add = (list: Iterable<File>) => {
    if (!largest) return
    const fresh = [...list].map((file) => ({ file, key: keys.current++ }))
    setUploads((u) => [...u, ...fresh.map((x) => ({ key: x.key, name: x.file.name }))])
    for (const { file, key } of fresh) tail.current = tail.current.then(async () => {
      try {
        await store(place, file, largest)
        if (on.current) await onStored()
        setUploads((u) => u.filter((x) => x.key !== key))
      } catch (error) {
        setUploads((u) => u.map((x) => (x.key === key ? { ...x, error } : x)))
      }
    })
  }
  return { uploads, add, close: (key: number) => setUploads((u) => u.filter((x) => x.key !== key)) }
}

type Props = { uploads: ReturnType<typeof useUploads>; files: ProjectFile[]; /** The address of a file, for deleting it. */ pathOf: (f: ProjectFile) => string; onRemoved: () => Promise<unknown>; /** They can only be read. */ fixed?: boolean }

/** Files that are on the server, below those that are on their way. */
export function FileList({ uploads: { uploads, close }, files, pathOf, onRemoved, fixed }: Props) {
  const [remove, setRemove] = useState<ProjectFile>()
  return (
    <>
      {(files.length > 0 || uploads.length > 0) && (
        <ItemGroup aria-label={t.files} className="gap-1.5">
          {uploads.map((u) => (
            <Item key={u.key} role="listitem" variant="muted" size="xs">
              <ItemMedia variant="icon">{u.error ? <FileWarningIcon className="text-destructive" /> : <Spinner />}</ItemMedia>
              <ItemContent className="min-w-0">
                <ItemTitle className="w-full"><bdi className="truncate">{u.name}</bdi></ItemTitle>
                {u.error ? <ItemDescription role="alert" className="line-clamp-none text-destructive">{textOfError(u.error)}</ItemDescription> : <ItemDescription role="status">{t.uploadingNow}</ItemDescription>}
              </ItemContent>
              {!!u.error && <ItemActions><IconButton label={`${t.close}: ${u.name}`} onClick={() => close(u.key)}><XIcon /></IconButton></ItemActions>}
            </Item>
          ))}
          {files.map((f) => (
            <Item key={f.id} role="listitem" variant="muted" size="xs">
              <ItemMedia variant="icon"><FileTextIcon /></ItemMedia>
              <ItemContent className="min-w-0">
                <ItemTitle className="w-full"><bdi className="truncate" title={f.name}>{f.name}</bdi></ItemTitle>
                <ItemDescription><bdi>{sizeText(f.size)}</bdi></ItemDescription>
              </ItemContent>
              <ItemActions className="gap-0">
                <Button size="icon-sm" variant="ghost" nativeButton={false} aria-label={`${t.download}: ${f.name}`} title={t.download} render={<a href={`/api/files/${f.id}`} download={f.name} />}><DownloadIcon /></Button>
                {!fixed && <Button type="button" size="icon-sm" variant="ghost" aria-label={`${t.remove}: ${f.name}`} title={t.remove} onClick={() => setRemove(f)}><Trash2Icon /></Button>}
              </ItemActions>
            </Item>
          ))}
        </ItemGroup>
      )}
      {remove && <Sure open onOpenChange={(o) => { if (!o) setRemove(undefined) }} title={sureOf(remove.name)} onDo={async () => { await call('DELETE', pathOf(remove)); await onRemoved() }} />}
    </>
  )
}
