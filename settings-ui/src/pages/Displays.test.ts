import { describe, expect, it } from 'vitest'
import Displays from './Displays.svelte'
import { mockBridge, mockState } from '../lib/mock'
import type { Display, State } from '../lib/protocol'
import { control, settle, show, text } from './test-support'

function display(id: string, name: string, left: number, top: number, right: number, bottom: number, primary = false): Display {
  const area = { left, top, right, bottom }
  return { id, name, area, work_area: area, refresh: 60, scale: 1, primary }
}

/** A in the middle; B portrait on its left and higher up; C wider, on the right. */
function three(): State {
  const state = mockState()
  state.displays = [
    display('A', 'Main', 0, 0, 1920, 1080, true),
    display('B', 'Portrait', -1080, -400, 0, 1520),
    display('C', 'Wide', 1920, 0, 5360, 1440),
  ]
  state.settings.assigned = { A: 1, B: 2, C: 1 }
  return state
}

const box = (id: string) => {
  const el = document.querySelector(`[data-display="${id}"]`) as HTMLElement
  const n = (v: string) => Number.parseFloat(v)
  return { left: n(el.style.left), top: n(el.style.top), width: n(el.style.width), height: n(el.style.height) }
}

describe('Displays', () => {
  it('display_map_keeps_arrangement', () => {
    const core = three()
    show(Displays, { bridge: mockBridge({ reachable: true, state: core }), core, onstate: () => {} })
    const [a, b, c] = ['A', 'B', 'C'].map(box)
    // Left to right: B, A, C, touching as on the desk.
    expect(b.left).toBeCloseTo(0, 5)
    expect(b.left + b.width).toBeCloseTo(a.left, 5)
    expect(a.left + a.width).toBeCloseTo(c.left, 5)
    expect(c.left + c.width).toBeCloseTo(100, 5)
    // B is portrait and starts higher than A.
    // Percentages of a map shaped like all displays together: 6440 × 1920.
    expect(b.height).toBeGreaterThan(b.width * (6440 / 1920))
    expect(b.top).toBeCloseTo(0, 5)
    expect(a.top).toBeGreaterThan(b.top)
    // Sizes keep their proportions: the wide one is wider than the main one.
    expect(c.width / a.width).toBeCloseTo(3440 / 1920, 5)
    expect(text()).toContain('Portrait')
    expect(text()).toContain('1080 × 1920')
  })

  it('choosing one picture across all sends one change', async () => {
    const core = three()
    const bridge = mockBridge({ reachable: true, state: core })
    show(Displays, { bridge, core, onstate: () => {} })
    const span = control('One picture across all displays')
    span.click()
    await settle()
    expect(bridge.requests).toEqual([{ type: 'set_settings', data: { spread: 'span' } }])
  })

  it('the sound comes from the chosen display', async () => {
    const core = three()
    const bridge = mockBridge({ reachable: true, state: core })
    show(Displays, { bridge, core, onstate: () => {} })
    const sound = control('Sound from')
    sound.value = 'B'
    sound.dispatchEvent(new Event('change', { bubbles: true }))
    await settle()
    expect(bridge.requests).toEqual([{ type: 'set_settings', data: { sound_display: 'B' } }])
  })
})
