import { describe, expect, it } from 'vitest'
import Taskbar from './Taskbar.svelte'
import { mockBridge, mockState } from '../lib/mock'
import type { State, TaskbarSettings } from '../lib/protocol'
import { control, settle, show, text, button } from './test-support'

const ALLOW = 'Allow the app to work inside Explorer'

function newWindows(core: State, status: State['taskbar']['status'] = { kind: 'needs_explorer_part' }) {
  core.taskbar = { method: 'not_here', status, build: 26300 }
  return core
}

function lastTaskbar(requests: unknown[]): TaskbarSettings {
  const last = requests.at(-1) as { data: { taskbar: TaskbarSettings } }
  return last.data.taskbar
}

function open(core: State) {
  const bridge = mockBridge({ reachable: true, state: core })
  show(Taskbar, { bridge, core, onstate: () => {} })
  return bridge
}

describe('Taskbar', () => {
  it('switching the look on sends the whole taskbar section', async () => {
    const bridge = open(mockState())
    control('Change how the taskbar looks').click()
    await settle()
    expect(lastTaskbar(bridge.requests).on).toBe(true)
  })

  it('explorer_switch_only_on_new_windows', () => {
    open(mockState())
    expect(() => control(ALLOW)).toThrow()
    document.body.innerHTML = ''
    open(newWindows(mockState()))
    expect(control(ALLOW).checked).toBe(false)
    expect(text()).toMatch(/If\s+Explorer stops twice in a short time/)
  })

  it('blur_hidden_with_explorer_part', () => {
    const core = mockState()
    core.settings.taskbar.on = true
    open(core)
    expect(() => control('Blur')).not.toThrow()
    document.body.innerHTML = ''
    const newer = newWindows(mockState(), { kind: 'on' })
    newer.settings.taskbar.on = true
    newer.taskbar.method = 'explorer_part'
    open(newer)
    expect(() => control('Blur')).toThrow()
    expect(() => control('Frosted')).not.toThrow()
  })

  it('turned_off_reason_shown', () => {
    const core = newWindows(mockState(), { kind: 'turned_off', reason: 'Explorer stopped twice soon after.' })
    core.settings.taskbar.on = true
    open(core)
    expect(text()).toContain('Explorer stopped twice soon after.')
  })

  it('situation_row_same_as_desktop_sends_null', async () => {
    const core = mockState()
    core.settings.taskbar.on = true
    const bridge = open(core)
    const row = control('A window is maximised') as unknown as HTMLSelectElement
    row.value = 'opaque'
    row.dispatchEvent(new Event('change', { bubbles: true }))
    await settle()
    expect(lastTaskbar(bridge.requests).maximised_window?.look).toBe('opaque')
    row.value = 'same'
    row.dispatchEvent(new Event('change', { bubbles: true }))
    await settle()
    expect(lastTaskbar(bridge.requests).maximised_window).toBeNull()
  })

  it('untested windows asks once', async () => {
    const core = newWindows(mockState(), { kind: 'untested' })
    core.settings.taskbar.on = true
    core.settings.taskbar.explorer_part = true
    core.taskbar.method = 'explorer_part'
    const bridge = open(core)
    expect(text()).toContain('not been checked on this version of Windows')
    button('Use it anyway')!.click()
    await settle()
    expect(lastTaskbar(bridge.requests).untested_ok).toBe(true)
  })

  it('status says when the look is on', () => {
    const core = mockState()
    core.settings.taskbar.on = true
    core.taskbar.status = { kind: 'on' }
    open(core)
    expect(text()).toContain('The taskbar look is on.')
  })
})
