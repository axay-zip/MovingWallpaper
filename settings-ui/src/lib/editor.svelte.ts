import type { Bridge } from './bridge'
import type { Settings, SettingsPatch, State } from './protocol'
import { sendPatch } from './settings'

/** Settings a page may change. */
type Key = keyof SettingsPatch & keyof Settings

/** The settings as a page shows them: a change shows at once, is sent as one
 * patch, and goes back with a reason if the core does not save it. Create it
 * while the page starts. */
export class SettingsEditor {
  s = $state<Settings>() as Settings
  problem = $state('')

  constructor(
    private bridge: () => Bridge,
    core: () => State,
    private onstate: (s: State) => void,
  ) {
    this.s = structuredClone($state.snapshot(core().settings))
    // What the core says is what shows, once it says it.
    $effect(() => {
      this.s = structuredClone($state.snapshot(core().settings))
    })
  }

  async set<K extends Key>(key: K, value: Settings[K]): Promise<void> {
    this.problem = ''
    const before = $state.snapshot(this.s[key]) as Settings[K]
    this.s[key] = value
    const patch: SettingsPatch = { [key]: value }
    const result = await sendPatch(this.bridge(), patch)
    if ('state' in result) this.onstate(result.state)
    else {
      this.s[key] = before
      this.problem = result.error
    }
  }
}
