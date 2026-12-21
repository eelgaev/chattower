import type { ComponentProps } from 'react'
import { Button } from './components/ui/button'
import { Tooltip, TooltipContent, TooltipTrigger } from './components/ui/tooltip'

/** A button with only a picture. Its name is in a tooltip and for screen readers. */
export function IconButton({ label, hint, ...props }: { label: string; hint?: string } & ComponentProps<typeof Button>) {
  return (
    <Tooltip>
      <TooltipTrigger render={<Button type="button" variant="ghost" size="icon-sm" aria-label={label} {...props} />} />
      <TooltipContent side="bottom" className="max-w-64">{hint ?? label}</TooltipContent>
    </Tooltip>
  )
}
