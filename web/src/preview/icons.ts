// The icons of lucide-react for previews of React components, as a script of its own: they are larger than
// everything else there together, so a page only gets them when its code imports them. The React they use is the
// one of react.ts, which the page has run before (see `outsideReact` in vite.config.ts).

import * as lucide from 'lucide-react'

Object.assign(self, { lucide })
