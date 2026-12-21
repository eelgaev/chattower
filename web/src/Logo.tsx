/** A castle tower with a chat bubble for a window. The same picture as public/logo.svg, in the colors of the theme. */
export function Logo({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 32 32" aria-hidden="true" className={className}>
      <rect width="32" height="32" rx="8" className="fill-primary" />
      <path className="fill-primary-foreground" d="M9 6.5h3v2.5h2.5V6.5h3v2.5H20V6.5h3V12l-2 1.5V22l2 1.5V26H9v-2.5l2-1.5v-8.5L9 12Z" />
      <path className="fill-primary" d="M13.6 14h4.8a1.6 1.6 0 0 1 1.6 1.6v2.6a1.6 1.6 0 0 1-1.6 1.6h-2.6l-1.9 1.5v-1.5h-.3A1.6 1.6 0 0 1 12 18.2v-2.6a1.6 1.6 0 0 1 1.6-1.6Z" />
    </svg>
  )
}
