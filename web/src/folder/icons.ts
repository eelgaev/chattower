import { baseName } from './disk'

// Pictures for files, by vscode-icons under CC BY-SA 4.0. See icons/LICENSE.md.

const urls = import.meta.glob<string>('./icons/*.svg', { eager: true, query: '?url', import: 'default' })

/** Whole names, for files whose ending says too little. */
const names: [RegExp, string][] = [
  [/^(dockerfile|containerfile|docker-compose|compose)\b|\.dockerfile$|^\.dockerignore$/, 'docker'], [/^\.git/, 'git'], [/^(package(-lock)?\.json|\.npm.*)$/, 'npm'],
  [/^tsconfig.*\.json$/, 'tsconfig-official'], [/^cargo\.(toml|lock)$/, 'cargo'], [/^(licen[cs]e|copying)(\.|$)/, 'license'], [/^\.env/, 'dotenv'], [/^\.editorconfig$/, 'editorconfig'],
  [/eslint/, 'eslint'], [/prettier/, 'prettier'], [/^vite\.config/, 'vite'], [/^pom\.xml$/, 'maven'], [/^(gradlew?|.*\.gradle)(\.|$)/, 'gradle'], [/^cmakelists\.txt$/, 'cmake'], [/^nginx.*\.conf$/, 'nginx'],
]
const kinds: Record<string, string> = Object.fromEntries(Object.entries({
  'js-official': 'js mjs cjs', 'typescript-official': 'ts mts cts', reactjs: 'jsx', reactts: 'tsx', json: 'json jsonc json5 jsonl', html: 'html htm xhtml', css: 'css', scss: 'scss sass', less: 'less', markdown: 'md markdown mdx',
  python: 'py pyi pyw', rust: 'rs', go: 'go', java: 'java', kotlin: 'kt kts', c: 'c', cpp: 'cpp cc cxx', cheader: 'h', cppheader: 'hpp hh hxx', csharp: 'cs', php: 'php', ruby: 'rb erb', swift: 'swift', lua: 'lua', r: 'r rmd',
  sql: 'sql', shell: 'sh bash zsh fish', powershell: 'ps1 psm1', bat: 'bat cmd', yaml: 'yaml yml', toml: 'toml', xml: 'xml xsl xsd plist', ini: 'ini cfg', config: 'conf config properties', vue: 'vue', svelte: 'svelte', astro: 'astro',
  image: 'png jpg jpeg gif webp ico bmp avif heic tiff', svg: 'svg', pdf2: 'pdf', audio: 'mp3 wav ogg flac m4a opus', video: 'mp4 webm mov mkv avi', zip: 'zip gz xz zst bz2 7z rar tar', font: 'ttf otf woff woff2', text: 'txt', log: 'log',
  binary: 'exe dll so dylib a o bin', excel: 'xls xlsx ods csv tsv', word: 'doc docx odt', powerpoint: 'ppt pptx', key: 'key pub', cert: 'pem crt cer', jupyter: 'ipynb', terraform: 'tf tfvars hcl', graphql: 'graphql gql', protobuf: 'proto',
  elixir: 'ex exs', haskell: 'hs', zig: 'zig', scala: 'scala', perl: 'pl pm', clojure: 'clj cljs edn', nim: 'nim', solidity: 'sol', tex: 'tex bib', sqlite: 'sqlite sqlite3 db', cmake: 'cmake', fsharp: 'fs fsx', julia: 'jl', erlang: 'erl', ocaml: 'ml mli',
  groovy: 'groovy', diff: 'diff patch', wasm: 'wasm', prisma: 'prisma', nix: 'nix',
}).flatMap(([icon, ends]) => ends.split(' ').map((e) => [e, icon])))

/** Some pictures can only be seen on one kind of background. */
const pick = (icon: string, dark: boolean) => (!dark && urls[`./icons/light-${icon}.svg`]) || urls[`./icons/${icon}.svg`] || urls['./icons/file.svg']!

export function iconOf(path: string, dark: boolean): string {
  const name = baseName(path).toLowerCase()
  return pick(names.find(([is]) => is.test(name))?.[1] ?? kinds[name.slice(name.lastIndexOf('.') + 1)] ?? 'file', dark)
}
export const folderIcon = (open: boolean) => pick(open ? 'folder-open' : 'folder', true)
