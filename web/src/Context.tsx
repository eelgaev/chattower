import { lang, t } from './i18n'
import type { Message } from './api'
import { cn } from './lib/utils'

/** How full the model's context is: what the newest reply that counted it says, against what the model can take. */
export type Fill = { used: number; max: number | null }

export function fillOf(messages: Message[], max: number | null | undefined): Fill | null {
  for (let i = messages.length - 1; i >= 0; i--) {
    const used = messages[i]!.context
    if (used) return { used, max: max || null }
  }
  return null
}

const short = (n: number) => new Intl.NumberFormat(lang, { notation: 'compact', maximumFractionDigits: n < 10_000 ? 1 : 0 }).format(n)
const share = (f: Fill) => (f.max ? Math.min(100, (f.used / f.max) * 100) : null)
/** Above this, the model soon forgets the beginning of the chat. */
const FULL = 80

/** Floats beside the chat when there is room for it. Frosted glass in the colours of the theme, solid for those who asked for less transparency. */
export function ContextCard({ fill, className, children }: { fill: Fill; className?: string; children?: React.ReactNode }) {
  const p = share(fill)
  return (
    <aside aria-label={t.contextLabel} className={cn(
      'pointer-events-auto w-44 rounded-xl border border-border/60 bg-popover/55 p-3 text-popover-foreground shadow-lg ring-1 ring-foreground/5 backdrop-blur-xl backdrop-saturate-150',
      'supports-[not(backdrop-filter:blur(1px))]:bg-popover [@media(prefers-reduced-transparency:reduce)]:bg-popover [@media(prefers-contrast:more)]:bg-popover',
      className)}>
      <div className="flex items-baseline gap-2 text-xs">
        <span className="text-muted-foreground">{t.contextLabel}</span>
        <span className="ms-auto tabular-nums">{fill.max ? `${short(fill.used)} / ${short(fill.max)}` : t.contextUsed.replace('{n}', short(fill.used))}</span>
      </div>
      {p !== null && (
        <div role="meter" aria-label={t.contextLabel} aria-valuemin={0} aria-valuemax={fill.max!} aria-valuenow={fill.used} aria-valuetext={`${Math.round(p)}%`}
          className="mt-2 h-1.5 overflow-hidden rounded-full bg-foreground/10">
          <div className={cn('h-full rounded-full transition-[width] duration-500', p >= FULL ? 'bg-destructive' : 'bg-primary')} style={{ width: `${p}%` }} />
        </div>
      )}
      {p !== null && p >= FULL && <p className="mt-2 text-xs text-muted-foreground">{t.contextFull}</p>}
      {children}
    </aside>
  )
}

/** The same in a small ring, for the message box when there is no room beside the chat. */
export function ContextRing({ fill, className }: { fill: Fill; className?: string }) {
  const p = share(fill)
  if (p === null) return null
  const r = 7, around = 2 * Math.PI * r
  const label = `${t.contextLabel}: ${short(fill.used)} / ${short(fill.max!)}`
  return (
    <span role="img" aria-label={label} title={label} className={cn('inline-flex size-7 items-center justify-center', className)}>
      <svg viewBox="0 0 18 18" className="size-4 -rotate-90">
        <circle cx="9" cy="9" r={r} fill="none" strokeWidth="2.5" className="stroke-muted" />
        <circle cx="9" cy="9" r={r} fill="none" strokeWidth="2.5" strokeLinecap="round" strokeDasharray={around} strokeDashoffset={around * (1 - p / 100)}
          className={p >= FULL ? 'stroke-destructive' : 'stroke-primary'} />
      </svg>
    </span>
  )
}
