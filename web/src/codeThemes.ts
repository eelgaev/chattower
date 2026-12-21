import { theme } from './theme'

// The colors of code, apart from the theme of the app. Everything that shows code reads them from here: chats now, and the editor later.

export type CodeColors = {
  dark: boolean; page: string; side: string; line: string; text: string; dim: string
  comment: string; keyword: string; string: string; number: string; function: string; type: string; tag: string; operator: string; builtin: string; variable: string; attr: string
}
const make = (dark: boolean, [page, side, line, text, dim]: string[], [comment, keyword, string, number, fn, type, tag, operator, builtin, variable, attr]: string[]) =>
  ({ dark, page, side, line, text, dim, comment, keyword, string, number, function: fn, type, tag, operator, builtin, variable, attr }) as CodeColors

/** Their names are the same in all languages. */
export const codeThemes = {
  onedark: { name: 'One Dark', colors: make(true, ['#282c34', '#21252b', '#3e4451', '#abb2bf', '#9da5b4'], ['#7f848e', '#c678dd', '#98c379', '#d19a66', '#61afef', '#e5c07b', '#e06c75', '#56b6c2', '#56b6c2', '#e06c75', '#d19a66']) },
  onelight: { name: 'One Light', colors: make(false, ['#fafafa', '#eaeaeb', '#dbdbdc', '#383a42', '#5c5f69'], ['#767985', '#a626a4', '#3d8b3c', '#986801', '#3a6fe0', '#a87100', '#d8402f', '#0178a8', '#0178a8', '#d8402f', '#986801']) },
  dracula: { name: 'Dracula', colors: make(true, ['#282a36', '#21222c', '#44475a', '#f8f8f2', '#b3b9d4'], ['#8b9ac9', '#ff79c6', '#f1fa8c', '#bd93f9', '#50fa7b', '#8be9fd', '#ff79c6', '#ff79c6', '#8be9fd', '#ffb86c', '#50fa7b']) },
  tokyo: { name: 'Tokyo Night', colors: make(true, ['#1a1b26', '#16161e', '#2f334d', '#c0caf5', '#9aa3cb'], ['#7982af', '#bb9af7', '#9ece6a', '#ff9e64', '#7aa2f7', '#2ac3de', '#f7768e', '#89ddff', '#7dcfff', '#c0caf5', '#73daca']) },
  nord: { name: 'Nord', colors: make(true, ['#2e3440', '#292e39', '#434c5e', '#d8dee9', '#b4bccb'], ['#8c9ab5', '#81a1c1', '#a3be8c', '#b48ead', '#88c0d0', '#8fbcbb', '#81a1c1', '#81a1c1', '#88c0d0', '#d8dee9', '#8fbcbb']) },
  monokai: { name: 'Monokai', colors: make(true, ['#272822', '#1e1f1c', '#49483e', '#f8f8f2', '#b5b3a3'], ['#9a947c', '#f92672', '#e6db74', '#ae81ff', '#a6e22e', '#66d9ef', '#f92672', '#f92672', '#66d9ef', '#fd971f', '#a6e22e']) },
  gruvbox: { name: 'Gruvbox', colors: make(true, ['#282828', '#1f2021', '#504945', '#ebdbb2', '#b8a994'], ['#a08e7d', '#fb4934', '#b8bb26', '#d3869b', '#b8bb26', '#fabd2f', '#8ec07c', '#fe8019', '#fe8019', '#83a598', '#8ec07c']) },
  githubdark: { name: 'GitHub Dark', colors: make(true, ['#0d1117', '#161b22', '#30363d', '#e6edf3', '#9198a1'], ['#8b949e', '#ff7b72', '#a5d6ff', '#79c0ff', '#d2a8ff', '#ffa657', '#7ee787', '#ff7b72', '#79c0ff', '#ffa657', '#79c0ff']) },
  github: { name: 'GitHub Light', colors: make(false, ['#ffffff', '#f6f8fa', '#d1d9e0', '#1f2328', '#59636e'], ['#59636e', '#cf222e', '#0a3069', '#0550ae', '#6639ba', '#953800', '#116329', '#cf222e', '#0550ae', '#953800', '#0550ae']) },
  solardark: { name: 'Solarized Dark', colors: make(true, ['#002b36', '#073642', '#16505e', '#a3b1b2', '#93a1a1'], ['#7b8f94', '#95a800', '#2aa198', '#dd5a8f', '#409fe0', '#c69a1c', '#409fe0', '#95a800', '#e0703f', '#409fe0', '#93a1a1']) },
  solarlight: { name: 'Solarized Light', colors: make(false, ['#fdf6e3', '#eee8d5', '#ddd6c1', '#4f666e', '#5f7076'], ['#6f7f80', '#667700', '#1d7d76', '#c22a71', '#1b70b0', '#8f6a00', '#1b70b0', '#667700', '#b8430f', '#1b70b0', '#5f7076']) },
}
/** `theme` is the colors of the app's own theme. */
export type CodeTheme = keyof typeof codeThemes | 'theme'

export function codeTheme(): CodeTheme {
  let saved: string | null = null
  try { saved = localStorage.getItem('code-theme') } catch { /* storage is blocked */ }
  if (saved === 'theme' || (saved && saved in codeThemes)) return saved as CodeTheme
  // Whoever needs more contrast gets it in code too.
  return theme() === 'contrast' ? 'theme' : 'onedark'
}

export function setCodeTheme(k: CodeTheme) {
  localStorage.setItem('code-theme', k)
  dispatchEvent(new Event('theme'))
}

/** What an element needs to be drawn in these colors, with everything in it. */
export function codeLook(k: CodeTheme): { 'data-theme'?: string; style?: Record<string, string> } {
  if (k === 'theme') return {}
  const { dark, ...colors } = codeThemes[k].colors
  return { 'data-theme': 'code', style: { '--c-scheme': dark ? 'dark' : 'light', ...Object.fromEntries(Object.entries(colors).map(([name, color]) => [`--c-${name}`, color])) } }
}
