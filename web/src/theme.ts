// The colors of each theme are in style.css. public/theme.js applies the saved one.
export const themes = ['system', 'light', 'sky', 'rose', 'paper', 'solar', 'mint', 'lavender', 'dark', 'onedark', 'tokyo', 'dracula', 'nord', 'gruvbox', 'ocean', 'forest', 'plum', 'coffee', 'black', 'contrast'] as const
export type Theme = (typeof themes)[number]

export function theme(): Theme {
  return themes.find((t) => t === document.documentElement.dataset.theme) ?? 'system'
}

export function setTheme(t: Theme) {
  document.documentElement.dataset.theme = t
  localStorage.setItem('theme', t)
  dispatchEvent(new Event('theme'))
}

const system = matchMedia('(prefers-color-scheme: dark)')

export function isDark(): boolean {
  const scheme = getComputedStyle(document.documentElement).colorScheme
  return scheme.includes('light') ? scheme.includes('dark') && system.matches : scheme.includes('dark')
}

/** Tells when `isDark` may have changed. */
export function onTheme(call: () => void): () => void {
  addEventListener('theme', call)
  system.addEventListener('change', call)
  return () => { removeEventListener('theme', call); system.removeEventListener('change', call) }
}
