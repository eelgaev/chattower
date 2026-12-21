import { Columns2Icon, PaperclipIcon, PlusIcon } from 'lucide-react'
import type { Usable } from './api'
import { DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger } from './components/ui/dropdown-menu'
import { InputGroupButton } from './components/ui/input-group'
import { t } from './i18n'

type Props = {
  onAttach: () => void
  /** There is room for more files. */
  room: boolean
  usable: Usable[]
  /** Lists what is off in this chat, like `web_search tools:2`. */
  off: string
  onSwitch: (off: string) => void
  /** Adds another model. Larger screens have a button for it. */
  onCompare?: () => void
}

/** Adds files, and switches what the model may use on and off for one chat. */
export function PlusMenu({ onAttach, room, usable, off, onSwitch, onCompare }: Props) {
  const list = off.split(' ').filter(Boolean)
  const flip = (what: string) => onSwitch((list.includes(what) ? list.filter((w) => w !== what) : [...list, what]).join(' '))
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={<InputGroupButton variant="outline" size="icon-sm" className="rounded-full" aria-label={t.plus} title={t.plus} />}><PlusIcon /></DropdownMenuTrigger>
      <DropdownMenuContent align="start" side="top" className="w-60">
        <DropdownMenuGroup>
          <DropdownMenuItem disabled={!room} onClick={onAttach}>
            <PaperclipIcon />
            <span className="flex min-w-0 flex-col">{t.attach}<span className="text-xs text-muted-foreground">{t.attachHint}</span></span>
          </DropdownMenuItem>
          {onCompare && (
            <DropdownMenuItem className="sm:hidden" onClick={onCompare}>
              <Columns2Icon />
              <span className="flex min-w-0 flex-col">{t.compare}<span className="text-xs text-muted-foreground">{t.compareHint}</span></span>
            </DropdownMenuItem>
          )}
        </DropdownMenuGroup>
        {usable.length > 0 && <DropdownMenuSeparator />}
        {usable.length > 0 && (
          <DropdownMenuGroup>
            <DropdownMenuLabel>{t.toolsTitle}</DropdownMenuLabel>
            {usable.map((u) => (
              <DropdownMenuCheckboxItem key={u.what} checked={!list.includes(u.what)} onCheckedChange={() => flip(u.what)}><bdi className="truncate">{u.name ?? t.parts[u.what] ?? u.what}</bdi></DropdownMenuCheckboxItem>
            ))}
          </DropdownMenuGroup>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
