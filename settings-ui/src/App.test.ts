import { afterEach, describe, expect, it } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import App from './App.svelte'
import { mockBridge, mockHost, mockState } from './lib/mock'

let app: Record<string, unknown> | undefined

afterEach(() => {
  if (app) unmount(app)
  app = undefined
  document.body.innerHTML = ''
})

async function settle() {
  for (let i = 0; i < 5; i++) await Promise.resolve()
  flushSync()
}

describe('App', () => {
  it('lost_core_shows_reconnect', async () => {
    const bridge = mockBridge({ reachable: false })
    app = mount(App, {
      target: document.body,
      props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'light', page: 'library' } },
    })
    await settle()
    const button = [...document.querySelectorAll('button')].find((b) =>
      b.textContent?.includes('Reconnect'),
    )
    expect(button).toBeDefined()
    expect(document.body.textContent).toContain('cannot reach')
    // The core is back: one click reconnects.
    bridge.setReachable(true)
    button!.click()
    await settle()
    expect(document.body.textContent).not.toContain('Reconnect')
    expect(document.body.textContent).toContain('Test App')
  })

  it('a core that goes away is noticed', async () => {
    const bridge = mockBridge({ reachable: true })
    app = mount(App, {
      target: document.body,
      props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'dark', page: 'library' } },
    })
    await settle()
    expect(document.body.textContent).not.toContain('Reconnect')
    bridge.loseCore()
    await settle()
    expect(document.body.textContent).toContain('Reconnect')
  })

  it('the theme is on the page from the start', async () => {
    const bridge = mockBridge({ reachable: true })
    app = mount(App, {
      target: document.body,
      props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'dark', page: 'library' } },
    })
    expect(document.documentElement.dataset.theme).toBe('dark')
  })
})

describe('App with the core', () => {
  it('shows the library and pauses from the status line', async () => {
    const bridge = mockBridge({ reachable: true })
    app = mount(App, {
      target: document.body,
      props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'light', page: 'library' } },
    })
    await settle()
    expect(document.body.textContent).toContain('Library')
    expect(document.body.textContent).toContain('Playing')
    const pause = [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Pause')
    pause!.click()
    await settle()
    expect(bridge.requests).toContainEqual({ type: 'pause', data: true })
  })

  it('says when the person paused it, and resumes', async () => {
    const state = mockState()
    state.paused = { 'display-1': 'User' }
    const bridge = mockBridge({ reachable: true, state })
    app = mount(App, {
      target: document.body,
      props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'light', page: 'library' } },
    })
    await settle()
    expect(document.body.textContent).toContain('Paused')
    const resume = [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Resume')
    resume!.click()
    await settle()
    expect(bridge.requests).toContainEqual({ type: 'pause', data: false })
  })

  it('files dropped on the window are added', async () => {
    const bridge = mockBridge({ reachable: true })
    const host = mockHost()
    app = mount(App, {
      target: document.body,
      props: { bridge, host, boot: { name: 'Test App', theme: 'light', page: 'library' } },
    })
    await settle()
    host.drop(['C:\\Videos\\dropped.mp4'])
    await settle()
    expect(bridge.requests).toContainEqual({ type: 'add_files', data: ['C:\\Videos\\dropped.mp4'] })
  })
})

describe('App pages', () => {
  it('moves between the pages', async () => {
    const bridge = mockBridge({ reachable: true })
    app = mount(App, {
      target: document.body,
      props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'light', page: 'library' } },
    })
    await settle()
    const tab = (name: string) => [...document.querySelectorAll('nav button')].find((b) => b.textContent?.trim() === name) as HTMLButtonElement
    expect(tab('Library').getAttribute('aria-current')).toBe('page')
    tab('Performance').click()
    await settle()
    expect(document.querySelector('h2')?.textContent).toBe('Performance')
    expect(tab('Performance').getAttribute('aria-current')).toBe('page')
  })

  it('opens the page the core asks for', async () => {
    const bridge = mockBridge({ reachable: true })
    app = mount(App, {
      target: document.body,
      props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'light', page: 'settings' } },
    })
    await settle()
    expect(document.querySelector('h2')?.textContent).toBe('Settings')
    bridge.push({ type: 'show_page', data: 'displays' })
    await settle()
    expect(document.querySelector('h2')?.textContent).toBe('Displays')
  })

  it('a theme chosen in Settings shows at once', async () => {
    const bridge = mockBridge({ reachable: true })
    app = mount(App, {
      target: document.body,
      props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'light', page: 'settings' } },
    })
    await settle()
    const dark = [...document.querySelectorAll('label')].find((l) => l.textContent?.trim() === 'Dark')!.querySelector('input')!
    dark.click()
    await settle()
    expect(document.documentElement.dataset.theme).toBe('dark')
  })
})

describe('App welcome', () => {
  it('shows the welcome page alone, then the library', async () => {
    const bridge = mockBridge({ reachable: true })
    app = mount(App, {
      target: document.body,
      props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'light', page: 'welcome', textScale: 1 } },
    })
    await settle()
    expect(document.body.textContent).toContain('Your wallpaper is live')
    expect(document.querySelector('nav')).toBeNull()
    ;[...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Choose another')!.click()
    await settle()
    expect(document.querySelector('h2')?.textContent).toBe('Library')
    expect(document.querySelector('nav')).not.toBeNull()
  })

  it('only Windows has a taskbar page and Windows wording', async () => {
    const text: string[] = []
    for (const system of ['windows', 'mac', 'linux'] as const) {
      const state = { ...mockState(), system }
      const bridge = { ...mockBridge({ reachable: true }), request: async () => ({ type: 'state' as const, data: state }) }
      app = mount(App, {
        target: document.body,
        props: { bridge, host: mockHost(), boot: { name: 'Test App', theme: 'light', page: 'settings' } },
      })
      await settle()
      const about = document.querySelector('details')
      about?.remove()
      text.push(document.body.textContent ?? '')
      unmount(app)
      app = undefined
      document.body.innerHTML = ''
    }
    expect(text[0]).toContain('Taskbar')
    expect(text[0]).toContain('Windows')
    expect(text[1]).not.toMatch(/Taskbar|Windows|installer/)
    expect(text[1]).toContain('Same as macOS')
    expect(text[2]).not.toMatch(/Taskbar|Windows|installer|Mac|still picture/)
    expect(text[2]).toContain('Same as the desktop')
    expect(text[2]).toContain('exec-once = moving-wallpaper --background')
  })
})
