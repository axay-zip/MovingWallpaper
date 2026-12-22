<script lang="ts">
  import type { Bridge } from '../lib/bridge'
  import type { Quality, State } from '../lib/protocol'
  import { SettingsEditor } from '../lib/editor.svelte'

  let { bridge, core, onstate }: { bridge: Bridge; core: State; onstate: (s: State) => void } = $props()

  const editor = new SettingsEditor(() => bridge, () => core, (state) => onstate(state))
  const example = $derived({ windows: 'game.exe', mac: 'Chess', linux: 'firefox' }[core.system])
  let program = $state('')
  let wrong = $state('')

  function add(e: SubmitEvent) {
    e.preventDefault()
    let name = program.trim().toLowerCase()
    if (name === '') return
    // A path would never match: programs are known by name only.
    if (/[\\/:]/.test(name)) {
      wrong = `Enter just the program name, such as ${example}, not where it is.`
      return
    }
    if (core.system === 'mac') name = name.replace(/\.app$/, '')
    else if (core.system === 'windows' && !name.endsWith('.exe')) name += '.exe'
    wrong = ''
    program = ''
    if (!editor.s.always_pause_for.includes(name)) void editor.set('always_pause_for', [...editor.s.always_pause_for, name])
  }

  const qualities: [Quality, string, string][] = [
    ['saver', 'Saver', 'Up to 24 pictures a second. Uses the least.'],
    ['balanced', 'Balanced', 'Up to 30 pictures a second. Smooth for most videos.'],
    ['smooth', 'Smooth', "Up to the video's own rate, never above the display's."],
  ]
  const rules: ['pause_full_screen' | 'pause_any_app' | 'pause_on_battery', string, string][] = $derived([
    ['pause_full_screen', 'Pause when an app is full screen', 'Also when windows cover the whole desktop.'],
    ['pause_any_app', 'Pause when any app is open', `Any window that is ${core.system === 'linux' ? 'on a workspace in view' : 'not minimised'}. This window does not count.`],
    ['pause_on_battery', 'Pause on battery', 'Only on laptops and tablets.'],
  ])
</script>

<div class="page-body">
  <h2>Performance</h2>

  <fieldset class="group">
    <legend>Quality</legend>
    {#each qualities as [value, label, note] (value)}
      <label class="choice">
        <input type="radio" name="quality" {value} checked={editor.s.quality === value} onchange={() => editor.set('quality', value)} />
        <span><span class="label">{label}</span><span class="note">{note}</span></span>
      </label>
    {/each}
  </fieldset>

  <fieldset class="group">
    <legend>When to pause</legend>
    {#each rules as [key, label, note] (key)}
      <label class="choice">
        <input type="checkbox" checked={editor.s[key]} onchange={(e) => editor.set(key, e.currentTarget.checked)} />
        <span><span class="label">{label}</span><span class="note">{note}</span></span>
      </label>
    {/each}
    <p class="note">
      {core.system === 'linux'
        ? 'It always pauses while the computer is locked or the screen is off.'
        : 'It always pauses while the computer is locked, the screen is off, or someone uses it remotely.'}
    </p>
  </fieldset>

  <div class="group">
    <h3>Always pause for these programs</h3>
    {#if editor.s.always_pause_for.length > 0}
      <ul class="programs">
        {#each editor.s.always_pause_for as name (name)}
          <li>
            <span>{name}</span>
            <button type="button" onclick={() => editor.set('always_pause_for', editor.s.always_pause_for.filter((n) => n !== name))}
              >Remove<span class="visually-hidden">{` ${name}`}</span></button
            >
          </li>
        {/each}
      </ul>
    {/if}
    <form class="add" onsubmit={add}>
      <label class="row">
        <span class="label">Program name</span>
        <input type="text" bind:value={program} placeholder={example} spellcheck="false" autocomplete="off" />
      </label>
      <button type="submit">Add</button>
    </form>
    {#if core.system === 'linux'}
      <p class="note">
        This is the name your desktop has for the program, its app ID or class. <code>swaymsg -t get_tree</code> lists
        them in Sway, <code>hyprctl clients</code> in Hyprland.
      </p>
    {/if}
    {#if wrong}<p class="problem" role="alert">{wrong}</p>{/if}
  </div>

  {#if editor.problem}<p class="problem" role="alert">{editor.problem}</p>{/if}
</div>

<style>
  .programs {
    list-style: none;
    margin: 0 0 12px;
    padding: 0;
    display: grid;
    gap: 6px;
    max-width: 26rem;
  }

  .programs li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 4px 4px 4px 10px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--surface);
  }

  .add {
    display: flex;
    gap: 8px;
    align-items: center;
    max-width: 26rem;
  }

  .add .row {
    flex: 1;
  }
</style>
