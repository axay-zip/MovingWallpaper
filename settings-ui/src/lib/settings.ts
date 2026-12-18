import type { Bridge } from './bridge'
import type { SettingsPatch, State } from './protocol'

/** Sends one change of the settings. The new state when it is saved, or a
 * plain sentence when it is not. */
export async function sendPatch(bridge: Bridge, patch: SettingsPatch): Promise<{ state: State } | { error: string }> {
  try {
    const reply = await bridge.request({ type: 'set_settings', data: patch })
    if (reply.type === 'state') return { state: reply.data }
    if (reply.type === 'error') return { error: reply.data.message }
    return { error: 'The change could not be saved.' }
  } catch {
    return { error: 'The background program cannot be reached, so the change was not saved.' }
  }
}
