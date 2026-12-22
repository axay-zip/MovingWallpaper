import { mount } from 'svelte'
import App from './App.svelte'
import './app.css'
import { type Boot, type Bridge, type Host, tauriBridge, tauriHost } from './lib/bridge'
import { resolveTheme, systemIsDark } from './lib/theme'

declare global {
  interface Window {
    /** Set by the window program before the page loads. */
    __BOOT__?: Boot
    __TAURI_INTERNALS__?: unknown
  }
}

// In a plain browser during development the address can choose what the
// window program would: ?page=welcome&theme=dark&zoom=1.5 (larger text).
const asked = import.meta.env.DEV ? new URLSearchParams(location.search) : new URLSearchParams()
if (asked.get('zoom')) document.documentElement.style.zoom = asked.get('zoom')!
const boot: Boot = window.__BOOT__ ?? {
  name: 'Settings',
  theme: asked.get('theme') === 'dark' ? 'dark' : asked.get('theme') === 'light' ? 'light' : resolveTheme('system', systemIsDark()),
  page: asked.get('page') ?? 'library',
  textScale: Number(asked.get('zoom') ?? 1),
}
document.title = boot.name

// The stand-ins exist only in development builds.
const inBrowser = import.meta.env.DEV && !window.__TAURI_INTERNALS__
async function devBridge(): Promise<Bridge> {
  const { mockBridge, mockState } = await import('./lib/mock')
  const state = mockState()
  const { sceneEntries } = await import('./lib/scenes')
  state.settings.library = [...sceneEntries(11), ...state.settings.library]
  if (asked.get('theme') === 'dark' || asked.get('theme') === 'light') state.settings.theme = boot.theme
  return mockBridge({ reachable: true, state })
}
const bridge: Bridge = inBrowser ? await devBridge() : await tauriBridge()
const host: Host = inBrowser ? (await import('./lib/mock')).mockHost() : await tauriHost()

mount(App, { target: document.getElementById('app')!, props: { bridge, host, boot } })
