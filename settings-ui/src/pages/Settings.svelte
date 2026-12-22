<script lang="ts">
  import notices from '../../../THIRD-PARTY-NOTICES.md?raw'
  import type { Bridge } from '../lib/bridge'
  import type { State, Theme } from '../lib/protocol'
  import { SettingsEditor } from '../lib/editor.svelte'

  let { bridge, core, onstate }: { bridge: Bridge; core: State; onstate: (s: State) => void } = $props()

  const editor = new SettingsEditor(() => bridge, () => core, (state) => onstate(state))
  const mac = $derived(core.system === 'mac')
  const words = $derived(
    {
      windows: {
        look: 'Same as Windows',
        start: 'sign in to Windows',
        update: 'Running a newer installer updates the app and keeps your settings.',
      },
      mac: {
        look: 'Same as macOS',
        start: 'log in to your Mac',
        update: 'Replacing the app with a newer one keeps your settings.',
      },
      linux: {
        look: 'Same as the desktop',
        start: 'log in',
        update: 'Installing a newer package keeps your settings.',
      },
    }[core.system],
  )
  const themes: [Theme, string][] = $derived([
    ['system', words.look],
    ['light', 'Light'],
    ['dark', 'Dark'],
  ])
</script>

<div class="page-body">
  <h2>Settings</h2>

  <fieldset class="group">
    <legend>Look of this window</legend>
    {#each themes as [value, label] (value)}
      <label class="choice">
        <input type="radio" name="theme" {value} checked={editor.s.theme === value} onchange={() => editor.set('theme', value)} />
        <span class="label">{label}</span>
      </label>
    {/each}
  </fieldset>

  <div class="group">
    <label class="choice">
      <input type="checkbox" checked={editor.s.start_with_computer} onchange={(e) => editor.set('start_with_computer', e.currentTarget.checked)} />
      <span>
        <span class="label">Start with the computer</span>
        <span class="note">The wallpaper starts quietly when you {words.start}.</span>
      </span>
    </label>
    {#if core.system === 'linux' && editor.s.start_with_computer}
      <p class="note sub">
        Sway and Hyprland may not start apps from the autostart folder by themselves. If yours does not, add this line
        to its settings:<br />
        Sway: <code>exec {__APP_COMMAND__} --background</code><br />
        Hyprland: <code>exec-once = {__APP_COMMAND__} --background</code>
      </p>
    {/if}
  </div>

  <!-- On Linux the last picture stays by itself; the person's own background is never changed. -->
  {#if core.system !== 'linux'}
    <div class="group" data-setting>
      <label class="choice">
        <input type="checkbox" checked={editor.s.set_still} onchange={(e) => editor.set('set_still', e.currentTarget.checked)} />
        <span>
          <span class="label">Set a still picture as the {mac ? 'desktop picture' : 'Windows background'}</span>
          <span class="note">
            A picture from the wallpaper shows whenever the video is not playing. Your own background comes back when
            you quit.
          </span>
        </span>
      </label>
      {#if editor.s.set_still}
        <label class="choice sub">
          <input
            type="checkbox"
            checked={editor.s.same_background_everywhere}
            onchange={(e) => editor.set('same_background_everywhere', e.currentTarget.checked)}
          />
          <span>
            <span class="label">My {mac ? 'desktops (Spaces)' : 'virtual desktops'} all show the same background</span>
            <span class="note">
              {#if mac}
                The app cannot see the pictures of your other desktops, so it sets the still picture only when you confirm
                this. A desktop with its own picture may keep it.
              {:else}
                Lets the app use the still picture while you have more than one virtual desktop. A desktop given its own
                picture in Task View may keep it.
              {/if}
            </span>
          </span>
        </label>
      {/if}
      {#if editor.s.set_still && core.still_note}
        <p class="warning">{core.still_note}</p>
      {/if}
    </div>
  {/if}

  {#if editor.problem}<p class="problem" role="alert">{editor.problem}</p>{/if}

  <div class="group about">
    <h3>About</h3>
    <p>Version {__APP_VERSION__}</p>
    <p class="note">
      The app never goes online, so it cannot tell you about new versions. They are at
      <span class="address">github.com/axay-zip/MovingWallpaper/releases</span>. 
      {words.update}
    </p>
    <details>
      <summary>Open-source notices</summary>
      <pre>{notices}</pre>
    </details>
  </div>
</div>

<style>
  .sub {
    margin: 10px 0 0 28px;
  }

  .warning {
    margin: 8px 0 0 28px;
    padding: 8px 12px;
    border-left: 3px solid var(--warn);
    background: var(--warn-bg);
    border-radius: 4px;
    max-width: 36rem;
  }

  .about p {
    margin: 0 0 8px;
  }

  .address,
  code {
    user-select: all;
  }

  summary {
    cursor: pointer;
  }

  pre {
    margin: 10px 0 0;
    padding: 12px;
    max-height: 320px;
    overflow: auto;
    white-space: pre;
    font: 12.5px/1.5 'Cascadia Mono', Consolas, monospace;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 6px;
  }
</style>
