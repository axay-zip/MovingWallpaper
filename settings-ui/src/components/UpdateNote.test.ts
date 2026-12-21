import { afterEach, describe, expect, it } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import UpdateNote, { changesFor } from './UpdateNote.svelte'
import { mockBridge, mockState } from '../lib/mock'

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

const CHANGES = `# Changes

Intro.

## 0.2.0

- Clocks.
- Calendars.

## 0.1.0

- The first version.
`

describe('UpdateNote', () => {
  it('finds the changes of one version', () => {
    expect(changesFor(CHANGES, '0.2.0')).toEqual(['Clocks.', 'Calendars.'])
    expect(changesFor(CHANGES, '0.1.0')).toEqual(['The first version.'])
    expect(changesFor(CHANGES, '9.9.9')).toEqual([])
  })

  it('shows once after an update and is dismissed', async () => {
    const core = mockState()
    core.updated_from = '0.1.0'
    const bridge = mockBridge({ reachable: true, state: core })
    let got = core
    app = mount(UpdateNote, {
      target: document.body,
      props: { bridge, core, version: '0.2.0', changes: CHANGES, onstate: (s: typeof core) => (got = s) },
    })
    expect(document.body.textContent).toContain('Updated to version 0.2.0')
    expect(document.body.textContent).toContain('Calendars.')
    ;[...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Got it')!.click()
    await settle()
    expect(bridge.requests).toContainEqual({ type: 'seen_update' })
    expect(got).toBeDefined()
  })

  it('shows nothing without an update', () => {
    const core = mockState()
    app = mount(UpdateNote, {
      target: document.body,
      props: { bridge: mockBridge({ reachable: true, state: core }), core, version: '0.2.0', changes: CHANGES, onstate: () => {} },
    })
    expect(document.body.textContent?.trim()).toBe('')
  })
})
