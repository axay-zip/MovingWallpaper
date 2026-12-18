<script lang="ts">
  import type { Bridge } from '../lib/bridge'
  import { mapDisplays } from '../lib/displayMap'
  import { nameOf } from '../lib/format'
  import type { Spread, State } from '../lib/protocol'
  import { SettingsEditor } from '../lib/editor.svelte'

  let { bridge, core, onstate }: { bridge: Bridge; core: State; onstate: (s: State) => void } = $props()

  const editor = new SettingsEditor(() => bridge, () => core, (state) => onstate(state))
  const map = $derived(mapDisplays(core.displays))
  const primary = $derived(core.displays.find((d) => d.primary) ?? core.displays[0])
  const heard = $derived(
    editor.s.sound_display && core.displays.some((d) => d.id === editor.s.sound_display) ? editor.s.sound_display : (primary?.id ?? ''),
  )
  const shows = (id: string) => {
    const wallpaper = editor.s.library.find((w) => w.id === editor.s.assigned[editor.s.spread === 'span' && primary ? primary.id : id])
    return wallpaper ? nameOf(wallpaper.path) : 'Nothing chosen'
  }

  const spreads: [Spread, string, string][] = [
    ['separate', 'A different wallpaper on each display', 'Choose one for each display in the library.'],
    ['same', 'The same wallpaper on all displays', 'Applying a wallpaper puts it on every display.'],
    ['span', 'One picture across all displays', 'One wallpaper is spread over all displays as they are arranged.'],
  ]
</script>

<div class="page-body">
  <h2>Displays</h2>

  {#if core.displays.length > 0}
    <div
      class="map"
      style:aspect-ratio={map.aspect}
      style:--aspect={map.aspect}
      role="img"
      aria-label="How your displays are arranged"
    >
      {#each map.placed as p (p.display.id)}
        <div
          class="screen"
          class:main={p.display.primary}
          data-display={p.display.id}
          style:left="{p.left}%"
          style:top="{p.top}%"
          style:width="{p.width}%"
          style:height="{p.height}%"
        >
          <span class="name">{p.display.name}</span>
          <span class="size">{p.display.area.right - p.display.area.left} × {p.display.area.bottom - p.display.area.top}</span>
          <span class="shows">{shows(p.display.id)}</span>
        </div>
      {/each}
    </div>
  {/if}

  <fieldset class="group">
    <legend>Wallpaper across displays</legend>
    {#each spreads as [value, label, note] (value)}
      <label class="choice">
        <input type="radio" name="spread" {value} checked={editor.s.spread === value} onchange={() => editor.set('spread', value)} />
        <span><span class="label">{label}</span><span class="note">{note}</span></span>
      </label>
    {/each}
  </fieldset>

  {#if core.displays.length > 1}
    <div class="group">
      <label class="row">
        <span class="label">Sound from</span>
        <select value={heard} onchange={(e) => editor.set('sound_display', e.currentTarget.value)}>
          {#each core.displays as d (d.id)}<option value={d.id}>{d.name}</option>{/each}
        </select>
      </label>
      <p class="note">Only one display plays sound. Wallpapers stay muted until you raise their volume in the library.</p>
    </div>
  {/if}

  {#if editor.problem}<p class="problem" role="alert">{editor.problem}</p>{/if}
</div>

<style>
  .map {
    position: relative;
    /* As wide as its shape allows within 520 × 220. */
    width: min(100%, 520px, calc(220px * var(--aspect)));
    margin: 0 0 28px;
  }

  .screen {
    position: absolute;
    box-sizing: border-box;
    border: 2px solid var(--line);
    border-radius: 4px;
    background: var(--surface);
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    overflow: hidden;
    /* A gap between neighbours, as on a desk. */
    outline: 3px solid var(--bg);
    outline-offset: -1px;
  }

  .screen.main {
    border-color: var(--accent);
  }

  .screen .name {
    font-weight: 600;
  }

  .screen .size,
  .screen .shows {
    color: var(--quiet);
    font-size: 12.5px;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
