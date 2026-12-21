// Runs before the first paint, so the page never flashes in another theme.
(() => {
  const root = document.documentElement
  const night = matchMedia('(prefers-color-scheme: dark)')
  const always = ['dark', 'ocean', 'forest', 'plum', 'coffee', 'black', 'onedark', 'tokyo', 'dracula', 'nord', 'gruvbox']
  const follows = ['system', 'contrast']
  const paint = () => {
    const theme = root.dataset.theme
    root.classList.toggle('dark', always.includes(theme) || (follows.includes(theme) && night.matches))
  }
  let saved
  try { saved = localStorage.getItem('theme') } catch { /* storage is blocked */ }
  root.dataset.theme = saved || 'system'
  paint()
  night.addEventListener('change', paint)
  new MutationObserver(paint).observe(root, { attributeFilter: ['data-theme'] })
})()
