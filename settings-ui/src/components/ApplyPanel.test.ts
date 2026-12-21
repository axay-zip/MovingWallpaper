import { afterEach, describe, expect, it } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import ApplyPanel from './ApplyPanel.svelte'
import { mockBridge, mockInspection, mockState } from '../lib/mock'
import type { Inspection, Scene, Wallpaper } from '../lib/protocol'
import { defaultScene } from '../lib/scenes'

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

const button = (name: string) =>
  [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === name)

async function open(change: (i: Inspection) => void = () => {}) {
  const inspection = mockInspection()
  change(inspection)
  const state = mockState()
  const bridge = mockBridge({ reachable: true, state, inspection })
  app = mount(ApplyPanel, {
    target: document.body,
    props: { bridge, core: state, wallpaper: state.settings.library[0] },
  })
  await settle()
  return bridge
}

describe('ApplyPanel', () => {
  it('shows the figures with what is free', async () => {
    await open()
    const text = document.body.textContent ?? ''
    expect(text).toContain('Before you apply')
    expect(text).toContain('about 39 MB')
    expect(text).toContain('about 356 MB')
    expect(text).toContain('of 9.0 GB free')
    expect(text).toContain('Comfortable for this computer')
  })

  it('unknown_is_not_reported in the panel', async () => {
    await open((i) => (i.limits.graphics_free = null))
    expect(document.body.textContent).toContain('Not reported by this system')
    expect(button('Apply')?.disabled).toBe(false)
  })

  it('shared_memory_shows_one_figure', async () => {
    await open((i) => (i.limits.shared_memory = true))
    const text = document.body.textContent ?? ''
    // 39 MB of memory and 356 MB of graphics memory, counted together.
    expect(text).toContain('about 395 MB')
    expect(text).not.toContain('Graphics memory')
    expect(text).toContain('uses the main memory')
  })

  it('heavy_asks_first', async () => {
    const bridge = await open((i) => (i.verdict = { Heavy: ['It would use more than half of the free memory.'] }))
    expect(document.body.textContent).toContain('It would use more than half of the free memory.')
    button('Apply')!.click()
    await settle()
    expect(bridge.requests.some((r) => r.type === 'apply')).toBe(false)
    button('Apply anyway')!.click()
    await settle()
    expect(bridge.requests).toContainEqual({
      type: 'apply',
      data: { id: 1, displays: ['display-1'], confirmed: true },
    })
  })

  it('comfortable applies at once', async () => {
    const bridge = await open()
    button('Apply')!.click()
    await settle()
    expect(bridge.requests).toContainEqual({
      type: 'apply',
      data: { id: 1, displays: ['display-1'], confirmed: false },
    })
    expect(document.body.textContent).toContain('In use now')
  })

  it('cannot_run_disables_apply_with_reason', async () => {
    await open((i) => (i.verdict = { CannotRun: 'Your computer does not have enough free memory for this.' }))
    expect(button('Apply')?.disabled).toBe(true)
    expect(document.body.textContent).toContain('Your computer does not have enough free memory for this.')
    expect(button('Make a smaller copy')).toBeDefined()
  })

  it('optimize_hidden_when_no_target', async () => {
    await open((i) => (i.can_optimize = false))
    expect(button('Make a smaller copy')).toBeUndefined()
  })
})

describe('ApplyPanel with a scene', () => {
  async function openScene() {
    const state = mockState()
    const clock: Wallpaper = {
      id: 9,
      kind: 'scene',
      path: 'scene:clock-9',
      fit: 'fill',
      speed: 1,
      volume: 0,
      scene: { ...defaultScene('clock') } as Scene,
    }
    state.settings.library.push(clock)
    const inspection = mockInspection()
    inspection.media.kind = 'scene'
    const bridge = mockBridge({ reachable: true, state, inspection })
    app = mount(ApplyPanel, {
      target: document.body,
      props: { bridge, core: state, wallpaper: clock },
    })
    await settle()
    return bridge
  }

  const control = (name: string) => {
    const label = [...document.querySelectorAll('label')].find((l) => l.textContent?.includes(name))
    return label?.querySelector('input, select') as HTMLInputElement | undefined
  }

  it('scene_panel_shows_scene_options', async () => {
    await openScene()
    const text = document.body.textContent ?? ''
    expect(text).toContain('Clock')
    expect(text).toContain('Drawn by the app')
    expect(control('Analogue')).toBeDefined()
    expect(control('Show seconds')).toBeDefined()
    expect(control('Fit')).toBeUndefined()
    expect(control('Volume')).toBeUndefined()
  })

  it('changing a scene option sends the whole entry', async () => {
    const bridge = await openScene()
    control('Show seconds')!.click()
    await settle()
    const sent = bridge.requests.at(-1) as { type: string; data: Wallpaper }
    expect(sent.type).toBe('set_wallpaper')
    expect(sent.data.scene).toMatchObject({ kind: 'clock', seconds: true })
  })

  it('place_picker_moves_the_clock', async () => {
    const bridge = await openScene()
    const topLeft = document.querySelector('input[name="place-9"][value="top_left"]') as HTMLInputElement
    expect(topLeft).not.toBeNull()
    topLeft.click()
    await settle()
    const sent = bridge.requests.at(-1) as { data: Wallpaper }
    expect(sent.data.scene).toMatchObject({ place: 'top_left' })
  })
})
