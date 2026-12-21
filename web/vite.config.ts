import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig, type Plugin } from 'vite'

/** The icons in src/preview/icons.ts use the React that the page already has, instead of bringing their own. */
const outsideReact: Plugin = {
  name: 'outside-react',
  enforce: 'pre',
  resolveId: (id, from) => (id === 'react' && from?.includes('/node_modules/lucide-react/') ? '\0outside-react' : null),
  load: (id) => (id === '\0outside-react' ? 'const R = self.React\nexport const { createContext, createElement, forwardRef, useContext, useEffect, useMemo, useState } = R\nexport default R' : null),
}

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { '@': new URL('./src', import.meta.url).pathname } },
  // The app only loads files from its own address, so nothing may be put inside the stylesheet.
  build: { assetsInlineLimit: 0 },
  // Scripts for inside of previews (src/preview), built as one file each.
  worker: { plugins: () => [outsideReact] },
  server: { proxy: { '/api': 'http://127.0.0.1:8181' } },
})
