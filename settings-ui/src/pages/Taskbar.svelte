<script lang="ts">
  import type { Bridge } from '../lib/bridge'
  import type { Appearance, Look, State, TaskbarSettings } from '../lib/protocol'
  import { SettingsEditor } from '../lib/editor.svelte'

  let { bridge, core, onstate }: { bridge: Bridge; core: State; onstate: (s: State) => void } = $props()

  const editor = new SettingsEditor(() => bridge, () => core, (state) => onstate(state))
  const t = $derived(editor.s.taskbar)
  /** Windows 11 22H2 and later draw the taskbar inside Explorer. */
  const newer = $derived(core.taskbar.method !== 'accent')
  const status = $derived(core.taskbar.status)

  const looks = $derived<[Look, string][]>([
    ['normal', "Windows' own"],
    ['clear', 'Clear'],
    ['opaque', 'Solid colour'],
    ['acrylic', 'Frosted'],
    ...(newer ? [] : ([['blur', 'Blur']] as [Look, string][])),
  ])

  type Situation = 'visible_window' | 'maximised_window' | 'start_open' | 'search_open' | 'task_view_open'
  const situations: [Situation, string][] = [
    ['visible_window', 'A window is open'],
    ['maximised_window', 'A window is maximised'],
    ['start_open', 'Start is open'],
    ['search_open', 'Search is open'],
    ['task_view_open', 'Task View is open'],
  ]

  function change(update: Partial<TaskbarSettings>) {
    editor.set('taskbar', { ...$state.snapshot(t), ...update } as TaskbarSettings)
  }

  function setDesktop(update: Partial<Appearance>) {
    change({ desktop: { ...t.desktop, ...update } })
  }

  function setSituation(key: Situation, value: string) {
    change({ [key]: value === 'same' ? null : { look: value as Look, color: t.desktop.color, line: t.desktop.line } })
  }

  const hex = (c: number) => '#' + (c & 0xffffff).toString(16).padStart(6, '0')
  const opacity = (c: number) => Math.round(((c >>> 24) * 100) / 255)
  const withRgb = (c: number, h: string) => (((c >>> 24) << 24) | parseInt(h.slice(1), 16)) >>> 0
  const withOpacity = (c: number, percent: number) => ((Math.round((percent * 255) / 100) << 24) | (c & 0xffffff)) >>> 0
</script>

<div class="page-body">
  <h2>Taskbar</h2>

  <div class="group">
    <label class="choice">
      <input type="checkbox" checked={t.on} onchange={(e) => change({ on: e.currentTarget.checked })} />
      <span>
        <span class="label">Change how the taskbar looks</span>
        <span class="note">Works with or without the moving wallpaper. Windows' own taskbar comes back when you turn this off or quit.</span>
      </span>
    </label>
  </div>

  {#if newer}
    <div class="group">
      <label class="choice">
        <input type="checkbox" checked={t.explorer_part} onchange={(e) => change({ explorer_part: e.currentTarget.checked })} />
        <span>
          <span class="label">Allow the app to work inside Explorer</span>
          <span class="note">
            Newer Windows 11 draws the taskbar inside Explorer, so the app has to place a small part of itself there. If
            Explorer stops twice in a short time, the app turns this off by itself. Some antivirus programs may warn about
            it.
          </span>
        </span>
      </label>
    </div>
  {/if}

  {#if t.on}
    <p class="look-status" aria-live="polite">
      {#if status.kind === 'on'}
        The taskbar look is on.
      {:else if status.kind === 'waiting'}
        Waiting for the taskbar. It changes as soon as Explorer shows it, at the latest when a window opens or closes.
      {:else if status.kind === 'needs_explorer_part'}
        This version of Windows 11 draws the taskbar inside Explorer. To change it, allow the app to work inside Explorer.
      {:else if status.kind === 'untested'}
        The part that works inside Explorer has not been checked on this version of Windows (build {core.taskbar.build}).
        <button type="button" onclick={() => change({ untested_ok: true })}>Use it anyway</button>
      {:else if status.kind === 'turned_off' || status.kind === 'failed'}
        <span class="warning">{status.reason}</span>
      {/if}
    </p>

    <fieldset class="group">
      <legend>On the desktop</legend>
      {#each looks as [value, label] (value)}
        <label class="choice">
          <input type="radio" name="desktop-look" {value} checked={t.desktop.look === value} onchange={() => setDesktop({ look: value })} />
          <span class="label">{label}</span>
        </label>
      {/each}
    </fieldset>

    {#if t.desktop.look !== 'normal'}
      <div class="group colour">
        <label>
          <span class="label">Colour</span>
          <input type="color" value={hex(t.desktop.color)} onchange={(e) => setDesktop({ color: withRgb(t.desktop.color, e.currentTarget.value) })} />
        </label>
        {#if t.desktop.look !== 'opaque'}
          <label>
            <span class="label">Strength of the colour</span>
            <input
              type="range"
              min="0"
              max="100"
              value={opacity(t.desktop.color)}
              onchange={(e) => setDesktop({ color: withOpacity(t.desktop.color, Number(e.currentTarget.value)) })}
            />
            <span class="quiet">{opacity(t.desktop.color)}%</span>
          </label>
        {/if}
      </div>
    {/if}

    <div class="group">
      <label class="choice">
        <input type="checkbox" checked={t.desktop.line} onchange={(e) => setDesktop({ line: e.currentTarget.checked })} />
        <span class="label">Show the line above the taskbar</span>
      </label>
    </div>

    <fieldset class="group when">
      <legend>When…</legend>
      {#each situations as [key, label] (key)}
        <label class="row">
          <span class="label">{label}</span>
          <select value={t[key]?.look ?? 'same'} onchange={(e) => setSituation(key, e.currentTarget.value)}>
            <option value="same">Same as on the desktop</option>
            {#each looks as [value, name] (value)}
              <option {value}>{name}</option>
            {/each}
          </select>
        </label>
      {/each}
      {#if newer}
        <p class="note">On newer Windows 11, Start and search share one window: the Start look is used for both, or the search look if Start has none.</p>
      {/if}
    </fieldset>
  {/if}

  {#if editor.problem}<p class="problem" role="alert">{editor.problem}</p>{/if}
</div>

<style>
  .look-status {
    margin: 0 0 16px;
    max-width: 40rem;
  }

  .look-status button {
    margin-left: 8px;
  }

  .warning {
    display: block;
    padding: 8px 12px;
    border-left: 3px solid var(--warn);
    background: var(--warn-bg);
    border-radius: 4px;
  }

  .colour {
    display: flex;
    flex-wrap: wrap;
    gap: 12px 24px;
    align-items: center;
  }

  .colour label {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }

  .when .row {
    display: grid;
    grid-template-columns: minmax(10rem, 14rem) minmax(0, 16rem);
    align-items: center;
    gap: 12px;
    padding: 4px 0;
  }
</style>
