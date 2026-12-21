// Installing the page as an app. Chrome and Edge offer it with an event, which can come before the app is drawn,
// so this is loaded first. Safari has no such event: there, people install it from its own menus.
import { useEffect, useState } from 'react'

type Offer = Event & { prompt: () => Promise<void>; userChoice: Promise<{ outcome: 'accepted' | 'dismissed' }> }

let offer: Offer | null = null
const watchers = new Set<() => void>()
const tell = () => watchers.forEach((f) => f())

addEventListener('beforeinstallprompt', (e) => { e.preventDefault(); offer = e as Offer; tell() })
addEventListener('appinstalled', () => { offer = null; tell() })

/** Already opened as an installed app. */
const installed = () => matchMedia('(display-mode: standalone)').matches || (navigator as { standalone?: boolean }).standalone === true

/** Where people install it themselves: Safari on iPhone and iPad (also iPads that say they are a Mac), and Safari on a Mac. */
function safari(): 'ios' | 'mac' | null {
  const ua = navigator.userAgent
  const ios = /iPhone|iPad|iPod/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1)
  if (ios) return 'ios'
  return /Macintosh/.test(ua) && /Safari\//.test(ua) && !/Chrome|Chromium|Edg\/|Firefox/.test(ua) ? 'mac' : null
}

const HIDDEN = 'install-hidden'

export function useInstall() {
  const [, redraw] = useState(0)
  const [hidden, setHidden] = useState(() => localStorage.getItem(HIDDEN) === '1')
  useEffect(() => { const f = () => redraw((n) => n + 1); watchers.add(f); return () => { watchers.delete(f) } }, [])
  const how = offer ? 'button' : installed() ? null : safari()
  return {
    /** How it can be installed here: with a button, by hand in Safari, or not at all. */
    how,
    /** The suggestion was put away. The menu still offers it. */
    hidden,
    hide: () => { localStorage.setItem(HIDDEN, '1'); setHidden(true) },
    install: async () => {
      const o = offer
      if (!o) return
      await o.prompt()
      if ((await o.userChoice).outcome === 'accepted') offer = null
      tell()
    },
  }
}
