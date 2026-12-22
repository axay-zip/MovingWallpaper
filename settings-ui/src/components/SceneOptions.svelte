<script lang="ts">
  import type { Backdrop, Place, Scene, System } from '../lib/protocol'

  let {
    scene,
    id,
    system,
    onchange,
  }: { scene: Scene; id: number; system: System; onchange: (s: Scene) => void } = $props()

  const places: [Place, string][] = [
    ['top_left', 'Top left'],
    ['top', 'Top'],
    ['top_right', 'Top right'],
    ['left', 'Left'],
    ['centre', 'Centre'],
    ['right', 'Right'],
    ['bottom_left', 'Bottom left'],
    ['bottom', 'Bottom'],
    ['bottom_right', 'Bottom right'],
  ]

  function set(patch: Partial<Scene>) {
    onchange({ ...scene, ...patch } as Scene)
  }

  const hex = (c: number) => '#' + (c & 0xffffff).toString(16).padStart(6, '0')
  const backdropOf = (s: Scene): Backdrop | null => ('backdrop' in s ? s.backdrop : null)
  const words = $derived(
    {
      windows: {
        hours: 'As Windows shows them',
        still: "The picture stands still while Windows' animation effects are turned off.",
      },
      mac: {
        hours: 'As the Mac shows them',
        still: 'The picture stands still while Reduce motion is on in the Accessibility settings.',
      },
      linux: {
        hours: 'As in your region',
        still: 'The picture stands still while your desktop is set to reduce motion.',
      },
    }[system],
  )
  const hours = (v: boolean | null) => (v === null ? 'system' : v ? '24' : '12')
</script>

<fieldset class="scene">
  <legend class="visually-hidden">What the scene shows</legend>

  {#if scene.kind === 'clock'}
    <div class="row" role="radiogroup" aria-label="Face">
      <label class="check"><input type="radio" name="face-{id}" checked={scene.face === 'digital'} onchange={() => set({ face: 'digital' })} /> Digital</label>
      <label class="check"><input type="radio" name="face-{id}" checked={scene.face === 'analogue'} onchange={() => set({ face: 'analogue' })} /> Analogue</label>
    </div>
    <label>
      <span>Hours</span>
      <select
        value={hours(scene.hours24)}
        onchange={(e) => {
          const v = e.currentTarget.value
          set({ hours24: v === 'system' ? null : v === '24' })
        }}
      >
        <option value="system">{words.hours}</option>
        <option value="24">24-hour</option>
        <option value="12">12-hour</option>
      </select>
    </label>
    <label class="check"><input type="checkbox" checked={scene.seconds} onchange={(e) => set({ seconds: e.currentTarget.checked })} /> Show seconds</label>
    <label class="check"><input type="checkbox" checked={scene.date} onchange={(e) => set({ date: e.currentTarget.checked })} /> Show the date</label>
  {:else if scene.kind === 'calendar'}
    <label class="check">
      <input type="checkbox" checked={scene.week_numbers} onchange={(e) => set({ week_numbers: e.currentTarget.checked })} /> Show week numbers
    </label>
  {:else}
    <label class="check">
      <input type="checkbox" checked={scene.follow_mouse} onchange={(e) => set({ follow_mouse: e.currentTarget.checked })} /> The koi come to the mouse
    </label>
  {/if}

  {#if scene.kind !== 'pond'}
    <div class="place" role="radiogroup" aria-label="Place on the screen">
      <span>Place</span>
      <div class="grid">
        {#each places as [value, label] (value)}
          <input
            type="radio"
            name="place-{id}"
            {value}
            aria-label={label}
            title={label}
            checked={scene.place === value}
            onchange={() => set({ place: value })}
          />
        {/each}
      </div>
    </div>
    <label>
      <span>Size</span>
      <input
        type="range"
        min="10"
        max="60"
        step="5"
        value={Math.round(scene.size * 100)}
        aria-valuetext="{Math.round(scene.size * 100)}% of the screen"
        onchange={(e) => set({ size: Number(e.currentTarget.value) / 100 })}
      />
      <output>{Math.round(scene.size * 100)}%</output>
    </label>
    {@const backdrop = backdropOf(scene)}
    <div class="row" role="radiogroup" aria-label="Behind it">
      <span>Behind it</span>
      <label class="check"><input type="radio" name="backdrop-{id}" checked={backdrop?.kind === 'moving'} onchange={() => set({ backdrop: { kind: 'moving' } })} /> {scene.kind === 'clock' ? 'Lanterns' : 'The sea'}</label>
      <label class="check">
        <input
          type="radio"
          name="backdrop-{id}"
          checked={backdrop?.kind === 'colour'}
          onchange={() => set({ backdrop: { kind: 'colour', color: 0x1e2649 } })}
        /> A colour
      </label>
      {#if backdrop?.kind === 'colour'}
        <input
          type="color"
          aria-label="Colour"
          value={hex(backdrop.color)}
          onchange={(e) => set({ backdrop: { kind: 'colour', color: parseInt(e.currentTarget.value.slice(1), 16) } })}
        />
      {/if}
    </div>
  {/if}
  {#if scene.kind === 'pond' || backdropOf(scene)?.kind === 'moving'}
    <p class="aside">{words.still}</p>
  {/if}
</fieldset>

<style>
  .scene {
    border: 0;
    padding: 0;
    margin: 0;
    display: grid;
    gap: 10px;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 14px;
  }

  .check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .place {
    display: flex;
    align-items: center;
    gap: 14px;
  }

  .grid {
    display: grid;
    grid-template-columns: repeat(3, 22px);
    gap: 4px;
    padding: 6px;
    border: 1px solid var(--line);
    border-radius: 6px;
  }

  .grid input {
    margin: 4px;
  }
</style>
