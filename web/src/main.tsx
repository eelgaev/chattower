import { createRoot } from 'react-dom/client'
import { App } from './App'
import { applyLang } from './i18n'
import './install'
import './style.css'

applyLang()
createRoot(document.getElementById('root')!).render(<App />)
