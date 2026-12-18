import { afterEach, describe, expect, it, vi } from 'vitest'
import Welcome from './Welcome.svelte'
import { mockBridge, mockHost, mockState } from '../lib/mock'
import type { State } from '../lib/protocol'
import { control, settle, show, text } from './test-support'

afterEach(() => vi.unstubAllGlobals())

function core(width: number, height: number): State {
  const state = mockState()
  state.displays[0].area = { left: 0, top: 0, right: width, bottom: height }
  return state
}

function welcome(state = core(1920, 1080)) {
  const bridge = mockBridge({ reachable: true, state })
  const host = mockHost()
  const opened: string[] = []
  show(Welcome, {
    bridge,
    core: state,
    host,
    textScale: 1,
    onstate: () => {},
    onlibrary: () => opened.push('library'),
  })
  return { bridge, host, opened }
}

const preview = () => document.querySelector('[data-preview]') as HTMLElement

function reducedMotion(on: boolean) {
  vi.stubGlobal('matchMedia', (query: string) => ({
    matches: on && query.includes('reduce'),
    media: query,
    addEventListener() {},
    removeEventListener() {},
  }))
}

describe('Welcome', () => {
  it('says the wallpaper is live, with the memory it uses', async () => {
    welcome()
    await settle()
    expect(text()).toContain('Your wallpaper is live')
    expect(text()).toContain('38 MB')
  })

  it('preview_has_display_shape', () => {
    for (const [w, h] of [
      [3440, 1440],
      [1920, 1080],
      [1080, 1920],
    ]) {
      welcome(core(w, h))
      expect(Number.parseFloat(preview().style.aspectRatio)).toBeCloseTo(w / h, 5)
      document.body.innerHTML = ''
    }
  })

  it('focus_starts_on_keep', async () => {
    welcome()
    await settle()
    expect(document.activeElement?.textContent?.trim()).toBe('Keep this wallpaper')
  })

  it('keeping finishes the welcome and closes the window', async () => {
    const { bridge, host } = welcome()
    await settle()
    ;(document.activeElement as HTMLButtonElement).click()
    await settle()
    expect(bridge.requests).toContainEqual({ type: 'finish_welcome' })
    expect(host.closed).toBe(true)
  })

  it('closing_counts_as_keep', async () => {
    const { bridge, host } = welcome()
    await settle()
    host.close()
    await settle()
    expect(bridge.requests).toContainEqual({ type: 'finish_welcome' })
  })

  it('choosing another opens the library', async () => {
    const { bridge, opened } = welcome()
    await settle()
    ;[...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Choose another')!.click()
    await settle()
    expect(bridge.requests).toContainEqual({ type: 'finish_welcome' })
    expect(opened).toEqual(['library'])
  })

  it('choices_are_saved_when_changed', async () => {
    const { bridge } = welcome()
    await settle()
    expect(control('Start with the computer').checked).toBe(true)
    expect(control('Pause when any app is open').checked).toBe(false)
    control('Start with the computer').click()
    await settle()
    control('Pause when any app is open').click()
    await settle()
    expect(bridge.requests).toEqual([
      { type: 'set_settings', data: { start_with_computer: false } },
      { type: 'set_settings', data: { pause_any_app: true } },
    ])
  })

  it('reduced_motion_stops_preview_motion', async () => {
    reducedMotion(true)
    const state = core(1920, 1080)
    state.thumbnails = { '1': 'C:\\thumbs\\1.jpg' }
    welcome(state)
    await settle()
    expect(preview().querySelector('video')).toBeNull()
    expect(preview().querySelector('img')?.getAttribute('src')).toBe('file:C:\\thumbs\\1.jpg')
    expect(document.querySelector('[data-splash]')).toBeNull()
  })

  it('plays the live wallpaper in the preview, muted', async () => {
    reducedMotion(false)
    welcome()
    await settle()
    const video = preview().querySelector('video')!
    expect(video.getAttribute('src')).toBe('file:C:\\Videos\\waves.mp4')
    expect(video.muted).toBe(true)
  })
})
