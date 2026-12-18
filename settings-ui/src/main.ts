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

const boot: Boot = window.__BOOT__ ?? {
  name: 'Settings',
  theme: resolveTheme('system', systemIsDark()),
  page: 'library',
}
document.title = boot.name

// The stand-ins exist only in development builds.
const inBrowser = import.meta.env.DEV && !window.__TAURI_INTERNALS__
const bridge: Bridge = inBrowser
  ? (await import('./lib/mock')).mockBridge({ reachable: true })
  : await tauriBridge()
const host: Host = inBrowser ? (await import('./lib/mock')).mockHost() : await tauriHost()

mount(App, { target: document.getElementById('app')!, props: { bridge, host, boot } })
