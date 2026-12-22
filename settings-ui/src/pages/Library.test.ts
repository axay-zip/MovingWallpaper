import { afterEach, describe, expect, it } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import Library from './Library.svelte'
import { mockBridge, mockState } from '../lib/mock'
import { sceneEntries } from '../lib/scenes'

let app: Record<string, unknown> | undefined

afterEach(() => {
  if (app) unmount(app)
  app = undefined
  document.body.innerHTML = ''
})

async function settle() {
  for (let i = 0; i < 8; i++) await Promise.resolve()
  flushSync()
}

function library(state = mockState(), picked: string[] | null = null) {
  const bridge = mockBridge({ reachable: true, state })
  app = mount(Library, {
    target: document.body,
    props: { bridge, core: state, fileUrl: (p: string) => `file:${p}`, pickFiles: async () => picked },
  })
  return bridge
}

const button = (name: string) =>
  [...document.querySelectorAll('button')].find((b) => b.textContent?.trim().startsWith(name))

describe('Library', () => {
  it('wallpaper_switch_sends_patch', async () => {
    const bridge = library()
    const label = [...document.querySelectorAll('label')].find((l) => l.textContent?.includes('Moving wallpaper'))
    const input = label!.querySelector('input') as HTMLInputElement
    expect(input.checked).toBe(true)
    input.click()
    await settle()
    expect(bridge.requests).toContainEqual({ type: 'set_settings', data: { wallpaper_on: false } })
  })

  it('scenes stand in the library like any wallpaper', async () => {
    const state = mockState()
    state.settings.library = [...sceneEntries(11), ...state.settings.library]
    library(state)
    const tiles = [...document.querySelectorAll('[data-tile]')] as HTMLElement[]
    const names = tiles.map((t) => t.querySelector('.name')!.textContent)
    expect(names).toEqual(['Lantern clock', 'Sea calendar', 'Koi pond', 'waves', 'stars'])
    expect(button('Add a scene')).toBeUndefined()
    tiles[2].click()
    await settle()
    expect(document.body.textContent).toContain('The koi come to the mouse')
  })

  it('empty_library_invites_adding', () => {
    const state = mockState()
    state.settings.library = []
    state.settings.assigned = {}
    library(state)
    expect(document.body.textContent).toContain('Your library is empty')
    expect(button('Add videos or GIFs')).toBeDefined()
  })

  it('added files go to the core', async () => {
    const bridge = library(mockState(), ['C:\\Videos\\new.mp4'])
    button('Add videos or GIFs')!.click()
    await settle()
    expect(bridge.requests).toContainEqual({ type: 'add_files', data: ['C:\\Videos\\new.mp4'] })
  })

  it('choosing a tile opens the panel for it', async () => {
    library()
    const tile = [...document.querySelectorAll('[data-tile]')][1] as HTMLElement
    tile.click()
    await settle()
    expect(document.body.textContent).toContain('Before you apply')
    expect(document.querySelector('[aria-pressed="true"]')?.textContent).toContain('stars')
  })

  it('tiles show their thumbnails', () => {
    const state = mockState()
    state.thumbnails = { '1': 'C:\\thumbs\\1.jpg' }
    library(state)
    const img = document.querySelector('img')
    expect(img?.getAttribute('src')).toBe('file:C:\\thumbs\\1.jpg')
  })
})
