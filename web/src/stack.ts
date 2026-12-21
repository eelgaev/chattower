export type Frame = { name?: string; place: string; library: boolean }

const LIBRARY = /node_modules|node:|<anonymous>|site-packages|dist-packages|\/lib\/python\d|<frozen /

/** Reads the stack trace of a JavaScript or Python program. Anything else gives `undefined`. */
export function parseStack(text: string): { error: string; frames: Frame[] } | undefined {
  const lines = text.trim().split('\n').map((l) => l.trim())
  const frames: Frame[] = []
  const frame = (place: string, name?: string) => frames.push({ place, name, library: LIBRARY.test(place) })
  let error: string[] = []
  if (lines.some((l) => l.startsWith('Traceback (most recent call last)'))) {
    // Python names the error at the end, and the newest call last.
    for (const l of lines) {
      const m = /^File "(.+)", line (\d+)(?:, in (.+))?$/.exec(l)
      if (m) { frame(`${m[1]}:${m[2]}`, m[3]); error = [] } else if (l) error.push(l)
    }
    frames.reverse()
    // The line of code that was running stands before the error.
    if (error.length > 1) error = error.slice(error.findIndex((l) => /^[\w.]+(:|$)/.test(l) && !l.startsWith('^')) || 1)
  } else {
    for (const l of lines) {
      const m = /^at (?:(.+) \((.+)\)|(.+:\d+))$/.exec(l)
      if (m) frame((m[2] ?? m[3])!, m[1]); else if (!frames.length) error.push(l)
    }
  }
  return frames.length && error.length ? { error: error.join('\n').trim(), frames } : undefined
}
