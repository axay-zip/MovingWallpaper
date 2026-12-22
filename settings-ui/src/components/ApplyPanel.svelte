<script lang="ts">
  import { untrack } from 'svelte'
  import type { Bridge } from '../lib/bridge'
  import { NOT_REPORTED, aboutSize, codecName, freeOf, isSupported, nameOf, size } from '../lib/format'
  import type { Fit, Inspection, Scene, State, Wallpaper } from '../lib/protocol'
  import SceneOptions from './SceneOptions.svelte'

  let { bridge, core, wallpaper }: { bridge: Bridge; core: State; wallpaper: Wallpaper } = $props()

  let inspection = $state<Inspection | null>(null)
  let failure = $state('')
  let confirming = $state(false)
  let applied = $state(false)
  let copying = $state<number | null>(null)
  // Where it goes: the displays already showing it, or else all of them.
  let chosen = $state<string[]>([])

  const supported = $derived(isSupported(wallpaper.kind))
  const verdict = $derived(inspection?.verdict ?? null)
  const heavy = $derived(verdict !== null && typeof verdict === 'object' && 'Heavy' in verdict ? verdict.Heavy : null)
  const cannot = $derived(verdict !== null && typeof verdict === 'object' && 'CannotRun' in verdict ? verdict.CannotRun : null)

  // A new wallpaper starts afresh.
  $effect(() => {
    const id = wallpaper.id
    untrack(() => {
      const showing = core.displays.filter((d) => core.settings.assigned[d.id] === id).map((d) => d.id)
      chosen = showing.length > 0 ? showing : core.displays.map((d) => d.id)
      confirming = false
      applied = false
    })
  })

  // Figures for this wallpaper on the chosen displays.
  $effect(() => {
    const id = wallpaper.id
    const displays = [...chosen]
    if (!untrack(() => supported)) {
      inspection = null
      return
    }
    inspection = null
    failure = ''
    void bridge.request({ type: 'inspect', data: { id, displays } }).then(
      (reply) => {
        if (reply.type === 'inspection') inspection = reply.data
        else if (reply.type === 'error') failure = reply.data.message
      },
      () => (failure = 'The figures could not be worked out.'),
    )
  })

  $effect(() =>
    bridge.onPush((push) => {
      if (push.type === 'optimize_progress' && push.data.id === wallpaper.id) {
        copying = push.data.percent >= 100 ? null : push.data.percent
      }
    }),
  )

  async function apply(confirmed: boolean) {
    failure = ''
    const reply = await bridge.request({
      type: 'apply',
      data: { id: wallpaper.id, displays: chosen, confirmed },
    })
    if (reply.type === 'inspection') {
      // The core found it heavy after all: it asks first, too.
      inspection = reply.data
      confirming = true
    } else if (reply.type === 'error') {
      failure = reply.data.message
    } else {
      confirming = false
      applied = true
    }
  }

  function onApply() {
    if (heavy) confirming = true
    else void apply(false)
  }

  async function optimize() {
    failure = ''
    const reply = await bridge.request({ type: 'optimize', data: wallpaper.id })
    if (reply.type === 'error') failure = reply.data.message
    else copying = 0
  }

  async function change(patch: Partial<Pick<Wallpaper, 'fit' | 'speed' | 'volume' | 'scene'>>) {
    await bridge.request({ type: 'set_wallpaper', data: { ...wallpaper, ...patch } })
  }

  function toggle(id: string, on: boolean) {
    const next = on ? [...chosen, id] : chosen.filter((d) => d !== id)
    if (next.length > 0) chosen = next
  }

  /** How much of what is free it takes, for the bar: 0 to 1. */
  const share = (used: number, free: number | null) => (free ? Math.min(1, used / free) : null)

  const decoding = (i: Inspection) =>
    i.media.kind === 'gif' || i.media.kind === 'scene'
      ? 'Drawn by the app'
      : i.hardware === true
        ? 'Graphics card'
        : i.hardware === false
          ? 'Processor'
          : 'Not known until it plays'

  // Follows the slider while it moves; the core hears it when let go.
  let heard = $state<number | null>(null)
  const volumeText = $derived.by(() => {
    const v = heard ?? wallpaper.volume
    return v === 0 ? 'Muted' : `${Math.round(v * 100)}%`
  })

  const fits: [Fit, string][] = [
    ['fill', 'Fill the screen'],
    ['contain', 'Show all of it'],
    ['stretch', 'Stretch to fit'],
  ]
  const speeds = [0.25, 0.5, 0.75, 1, 1.5, 2, 4]
</script>

<section class="panel" aria-labelledby="panel-title">
  <h2 id="panel-title">Before you apply</h2>
  <p class="file">{nameOf(wallpaper.path)}</p>

  {#if !supported}
    <p class="problem">Not supported by this version. It stays in your library.</p>
  {:else if inspection}
    {@const i = inspection}
    <p class="quiet">
      {i.media.width} × {i.media.height}{i.media.kind === 'video'
        ? `, ${Math.round(i.media.fps)} fps, ${codecName(i.media.codec)}`
        : i.media.kind === 'scene'
          ? ', drawn by the app'
          : ', GIF'}
    </p>

    <dl class="figures">
      {#if i.limits.shared_memory}
        {@const together = i.estimate.ram + i.estimate.graphics}
        {@render figure('Memory', together, i.limits.ram_free)}
        <p class="aside">This computer's graphics card uses the main memory, so both are counted together.</p>
      {:else}
        {@render figure('Memory', i.estimate.ram, i.limits.ram_free)}
        {@render figure('Graphics memory', i.estimate.graphics, i.limits.graphics_free)}
      {/if}
      <div class="row">
        <dt>Video decoding</dt>
        <dd>{decoding(i)}</dd>
      </div>
    </dl>
    {#if !i.estimate.measured}
      <p class="aside">Worked out from the file, because a short trial was not possible.</p>
    {/if}

    {#if cannot}
      <p class="verdict cannot" role="status">This computer cannot play it. {cannot}</p>
    {:else if heavy}
      <div class="verdict heavy" role="status">
        <p>Heavy for this computer.</p>
        <ul>
          {#each heavy as reason (reason)}<li>{reason}</li>{/each}
        </ul>
      </div>
    {:else}
      <p class="verdict fine" role="status">Comfortable for this computer.</p>
    {/if}

    {#if applied}
      <p class="aside" aria-live="polite">
        In use now: {aboutSize(core.usage.ram)} of memory, {aboutSize(core.usage.graphics)} of graphics memory.
      </p>
    {/if}

    <details class="limits">
      <summary>This computer's limits</summary>
      <dl>
        <div class="row"><dt>Memory</dt><dd>{size(i.limits.ram_total)}</dd></div>
        {#if i.limits.shared_memory}
          <div class="row"><dt>Graphics card</dt><dd>Uses the main memory</dd></div>
        {:else}
          <div class="row">
            <dt>Graphics memory</dt>
            <dd>{i.limits.graphics_total === null ? NOT_REPORTED : size(i.limits.graphics_total)}</dd>
          </div>
        {/if}
        {#if i.media.kind === 'video'}
          <div class="row">
            <dt>Largest {codecName(i.media.codec)} video</dt>
            <dd>{i.limits.max_size ? `${i.limits.max_size[0]} × ${i.limits.max_size[1]}` : NOT_REPORTED}</dd>
          </div>
        {/if}
        {#each core.displays as d (d.id)}
          <div class="row">
            <dt>{d.name}</dt>
            <dd>{d.area.right - d.area.left} × {d.area.bottom - d.area.top} at {d.refresh} Hz</dd>
          </div>
        {/each}
      </dl>
    </details>
  {:else if failure === ''}
    <p class="quiet" aria-live="polite">Working out what it needs…</p>
  {/if}

  {#if supported}
    <fieldset class="options">
      <legend class="visually-hidden">How it plays</legend>
      {#if wallpaper.scene}
        <SceneOptions system={core.system} scene={wallpaper.scene} id={wallpaper.id} onchange={(scene: Scene) => change({ scene })} />
      {:else}
      <label>
        <span>Fit</span>
        <select value={wallpaper.fit} onchange={(e) => change({ fit: e.currentTarget.value as Fit })}>
          {#each fits as [value, label] (value)}<option {value}>{label}</option>{/each}
        </select>
      </label>
      <label>
        <span>Speed</span>
        <select value={String(wallpaper.speed)} onchange={(e) => change({ speed: Number(e.currentTarget.value) })}>
          {#each speeds as s (s)}<option value={String(s)}>{s === 1 ? 'Normal' : `${s}×`}</option>{/each}
        </select>
      </label>
      {#if wallpaper.kind === 'video'}
        <label class="volume">
          <span>Volume</span>
          <input
            type="range"
            min="0"
            max="100"
            step="5"
            value={Math.round(wallpaper.volume * 100)}
            onchange={(e) => change({ volume: Number(e.currentTarget.value) / 100 })}
            aria-valuetext={volumeText}
            oninput={(e) => (heard = Number(e.currentTarget.value) / 100)}
          />
          <output>{volumeText}</output>
        </label>
        {#if wallpaper.volume > 0 && wallpaper.speed !== 1}
          <p class="aside">Sound plays only at normal speed.</p>
        {/if}
      {/if}
      {/if}
      {#if core.displays.length > 1}
        <div class="displays" role="group" aria-label="Show on">
          <span>Show on</span>
          {#each core.displays as d (d.id)}
            <label class="check">
              <input type="checkbox" checked={chosen.includes(d.id)} onchange={(e) => toggle(d.id, e.currentTarget.checked)} />
              {d.name}
            </label>
          {/each}
        </div>
      {/if}
    </fieldset>
  {/if}

  {#if failure}
    <p class="problem" role="alert">{failure}</p>
  {/if}

  {#if confirming && heavy}
    <div class="confirm" role="alertdialog" aria-labelledby="confirm-text">
      <p id="confirm-text">It may slow this computer down. Apply it anyway?</p>
      <div class="actions">
        <button type="button" onclick={() => (confirming = false)}>Cancel</button>
        <button type="button" class="primary" onclick={() => apply(true)}>Apply anyway</button>
      </div>
    </div>
  {:else}
    <div class="actions">
      {#if copying !== null}
        <span class="quiet" aria-live="polite">Making a smaller copy: {copying}%</span>
        <button type="button" onclick={() => bridge.request({ type: 'cancel_optimize' })}>Stop</button>
      {:else if inspection?.can_optimize && wallpaper.kind !== 'scene'}
        <button type="button" onclick={optimize}>Make a smaller copy</button>
      {/if}
      <button
        type="button"
        class="primary"
        disabled={!supported || cannot !== null || inspection === null}
        onclick={onApply}>Apply</button
      >
    </div>
  {/if}
</section>

{#snippet figure(label: string, used: number, free: number | null)}
  {@const part = share(used, free)}
  <div class="row">
    <dt>{label}</dt>
    <dd>
      <span class="value">{aboutSize(used)}</span>
      <span class="free">{freeOf(free)}</span>
      {#if part !== null}
        <!-- The mark at half is where "heavy" begins. -->
        <span class="meter" class:over={part > 0.5} aria-hidden="true">
          <span class="fill" style:width="{Math.max(part * 100, 1.5)}%"></span>
          <span class="half"></span>
        </span>
      {/if}
    </dd>
  </div>
{/snippet}

<style>
  .panel {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
  }

  .file {
    margin: -8px 0 0;
    font-size: 18px;
    font-weight: 600;
    overflow-wrap: anywhere;
  }

  p {
    margin: 0;
  }

  .quiet,
  .aside {
    color: var(--quiet);
  }

  .aside {
    font-size: 12.5px;
  }

  dl {
    margin: 0;
    display: grid;
    gap: 10px;
  }

  .row {
    display: grid;
    grid-template-columns: 9.5rem 1fr;
    gap: 2px 12px;
    align-items: baseline;
  }

  dt {
    color: var(--quiet);
  }

  dd {
    margin: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 2px 8px;
    font-variant-numeric: tabular-nums;
  }

  .value {
    font-weight: 600;
  }

  .free {
    color: var(--quiet);
  }

  .meter {
    position: relative;
    flex-basis: 100%;
    height: 6px;
    margin-top: 4px;
    border-radius: 3px;
    background: var(--well);
  }

  .meter .fill {
    position: absolute;
    inset: 0 auto 0 0;
    border-radius: 3px;
    background: var(--accent);
  }

  .meter.over .fill {
    background: var(--warn);
  }

  .meter .half {
    position: absolute;
    left: 50%;
    top: -3px;
    bottom: -3px;
    width: 1px;
    background: var(--quiet);
  }

  .verdict {
    padding: 10px 12px;
    border-radius: 6px;
    border-left: 3px solid;
  }

  .verdict ul {
    margin: 4px 0 0;
    padding-left: 18px;
  }

  .fine {
    border-color: var(--good);
    background: var(--good-bg);
  }

  .heavy {
    border-color: var(--warn);
    background: var(--warn-bg);
  }

  .cannot,
  .problem {
    color: var(--danger);
  }

  .cannot {
    border-color: var(--danger);
    background: var(--danger-bg);
  }

  .limits summary {
    cursor: pointer;
    color: var(--quiet);
  }

  .limits dl {
    margin-top: 10px;
  }

  .options {
    margin: 0;
    padding: 12px 0 0;
    border: 0;
    border-top: 1px solid var(--line);
    display: grid;
    gap: 10px;
  }

  .options label:not(.check) {
    display: grid;
    grid-template-columns: 9.5rem 1fr;
    gap: 12px;
    align-items: center;
  }

  .options label > span,
  .displays > span {
    color: var(--quiet);
  }

  .options label.volume {
    grid-template-columns: 9.5rem 1fr 3.5rem;
  }

  output {
    color: var(--quiet);
    font-variant-numeric: tabular-nums;
    text-align: right;
  }

  .displays {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 16px;
  }

  .displays > span {
    width: 100%;
  }

  .check {
    display: inline-flex;
    gap: 6px;
    align-items: center;
  }

  select {
    font: inherit;
    padding: 4px 6px;
    border-radius: 6px;
    border: 1px solid var(--line);
    background: var(--surface);
    color: var(--text);
  }

  input[type='range'] {
    accent-color: var(--accent);
  }

  .confirm {
    padding: 12px;
    border: 1px solid var(--warn);
    border-radius: 6px;
    display: grid;
    gap: 10px;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 8px;
  }

  .actions .quiet {
    margin-right: auto;
  }

  .visually-hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
</style>
