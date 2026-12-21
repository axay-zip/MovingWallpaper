import { describe, expect, it } from 'vitest'
import Settings from './Settings.svelte'
import { mockBridge, mockState } from '../lib/mock'
import { control, settle, show, text } from './test-support'

describe('Settings', () => {
  it('slideshow_reason_is_shown beside the still switch', () => {
    const core = mockState()
    core.still_note = 'Your background is a slideshow. The app could not put it back exactly afterwards, so it leaves it alone.'
    show(Settings, { bridge: mockBridge({ reachable: true, state: core }), core, onstate: () => {} })
    const still = control('Set a still picture as the Windows background')
    const section = still.closest('[data-setting]')!
    expect(section.textContent).toContain('Your background is a slideshow.')
  })

  it('the theme changes with one patch', async () => {
    const core = mockState()
    const bridge = mockBridge({ reachable: true, state: core })
    show(Settings, { bridge, core, onstate: () => {} })
    control('Dark').click()
    await settle()
    expect(bridge.requests).toEqual([{ type: 'set_settings', data: { theme: 'dark' } }])
  })

  it('same_background_switch_sends_patch', async () => {
    const core = mockState()
    const bridge = mockBridge({ reachable: true, state: core })
    show(Settings, { bridge, core, onstate: () => {} })
    control('My virtual desktops all show the same background').click()
    await settle()
    expect(bridge.requests).toEqual([{ type: 'set_settings', data: { same_background_everywhere: true } }])
  })

  it('same_background_switch_hidden_without_stills', () => {
    const core = mockState()
    core.settings.set_still = false
    show(Settings, { bridge: mockBridge({ reachable: true, state: core }), core, onstate: () => {} })
    expect(() => control('My virtual desktops all show the same background')).toThrow()
  })

  it('says where new versions come from', () => {
    const core = mockState()
    show(Settings, { bridge: mockBridge({ reachable: true, state: core }), core, onstate: () => {} })
    expect(text()).toContain('github.com/axay-zip/MovingWallpaper/releases')
    expect(text()).toMatch(/never\s+goes online/)
  })

  it('shows the version and the open-source notices', () => {
    const core = mockState()
    show(Settings, { bridge: mockBridge({ reachable: true, state: core }), core, onstate: () => {} })
    expect(text()).toMatch(/Version \d+\.\d+\.\d+/)
    expect(text()).toContain('Open-source notices')
  })
})
