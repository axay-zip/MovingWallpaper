import { describe, expect, it } from 'vitest'
import Performance from './Performance.svelte'
import { mockBridge, mockState } from '../lib/mock'
import { button, control, settle, show, text } from './test-support'

function page(refuse = false) {
  const core = mockState()
  const bridge = mockBridge({ reachable: true, state: core, refuseSettings: refuse })
  let latest = core
  show(Performance, { bridge, core, onstate: (s: typeof core) => (latest = s) })
  return { bridge, latest: () => latest }
}

describe('Performance', () => {
  it('each_switch_sends_one_patch', async () => {
    const { bridge, latest } = page()
    control('Pause when an app is full screen').click()
    await settle()
    expect(bridge.requests).toEqual([{ type: 'set_settings', data: { pause_full_screen: false } }])
    expect(latest().settings.pause_full_screen).toBe(false)
    control('Saver').click()
    await settle()
    expect(bridge.requests[1]).toEqual({ type: 'set_settings', data: { quality: 'saver' } })
    expect(bridge.requests).toHaveLength(2)
  })

  it('failed_patch_reverts_switch', async () => {
    page(true)
    const box = control('Pause on battery')
    expect(box.checked).toBe(false)
    box.click()
    await settle()
    expect(control('Pause on battery').checked).toBe(false)
    expect(text()).toContain('The settings could not be saved.')
  })

  it('pause_list_rejects_paths', async () => {
    const { bridge } = page()
    const name = control('Program name')
    name.value = 'C:\\Games\\shooter.exe'
    name.dispatchEvent(new Event('input', { bubbles: true }))
    button('Add')!.click()
    await settle()
    expect(text()).toContain('Enter just the program name, such as game.exe')
    expect(bridge.requests).toEqual([])

    name.value = 'Shooter.EXE'
    name.dispatchEvent(new Event('input', { bubbles: true }))
    button('Add')!.click()
    await settle()
    expect(bridge.requests).toEqual([
      { type: 'set_settings', data: { always_pause_for: ['game.exe', 'shooter.exe'] } },
    ])
  })

  it('a program on Linux is known by its plain name', async () => {
    const core = { ...mockState(), system: 'linux' as const }
    core.settings.always_pause_for = []
    const bridge = mockBridge({ reachable: true, state: core })
    show(Performance, { bridge, core, onstate: () => {} })
    const name = control('Program name')
    name.value = 'org.mozilla.Firefox'
    name.dispatchEvent(new Event('input', { bubbles: true }))
    button('Add')!.click()
    await settle()
    expect(bridge.requests).toEqual([
      { type: 'set_settings', data: { always_pause_for: ['org.mozilla.firefox'] } },
    ])
    expect(text()).not.toMatch(/minimised|remotely|\.exe/)
  })

  it('a listed program can be taken off', async () => {
    const { bridge } = page()
    button('Remove game.exe')!.click()
    await settle()
    expect(bridge.requests).toEqual([{ type: 'set_settings', data: { always_pause_for: [] } }])
  })
})
