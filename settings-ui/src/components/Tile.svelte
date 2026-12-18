<script lang="ts">
  import { Film } from '@lucide/svelte'
  import { isSupported, nameOf } from '../lib/format'
  import type { Wallpaper } from '../lib/protocol'

  let {
    wallpaper,
    thumbnail,
    preview,
    problem,
    showing,
    selected,
    shape,
    onselect,
  }: {
    wallpaper: Wallpaper
    /** URL of the small picture, once the core has made it. */
    thumbnail: string | null
    /** URL of the file itself, for the preview while hovered. */
    preview: string | null
    problem: string | null
    /** Names of the displays it is on. */
    showing: string[]
    selected: boolean
    /** Width over height of the main display: tiles look like it. */
    shape: number
    onselect: () => void
  } = $props()

  let hovered = $state(false)
  // A preview that cannot load is not tried again; the picture stays.
  let failed = $state(false)
  const calm = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches
  const supported = $derived(isSupported(wallpaper.kind))
  // One tile plays at a time: only the hovered one has a preview element.
  const playing = $derived(hovered && !calm && supported && !problem && !failed && preview !== null)
  const note = $derived(
    problem ??
      (!supported
        ? 'Not supported by this version'
        : showing.length > 0
          ? `On ${showing.join(' and ')}`
          : null),
  )
</script>

<button
  type="button"
  class="tile"
  class:selected
  data-tile
  aria-pressed={selected}
  onclick={onselect}
  onpointerenter={() => (hovered = true)}
  onpointerleave={() => (hovered = false)}
  onfocus={() => (hovered = true)}
  onblur={() => (hovered = false)}
>
  <span class="screen" style:aspect-ratio={shape} class:faded={problem !== null || !supported}>
    {#if thumbnail}
      <img src={thumbnail} alt="" />
    {:else}
      <span class="blank"><Film size={28} strokeWidth={1.5} aria-hidden="true" /></span>
    {/if}
    <!-- On top of the picture, so a preview that cannot load leaves it showing. -->
    {#if playing && wallpaper.kind === 'gif'}
      <img src={preview} alt="" onerror={() => (failed = true)} />
    {:else if playing}
      <video src={preview} muted autoplay loop playsinline onerror={() => (failed = true)}></video>
    {/if}
  </span>
  <span class="name">{nameOf(wallpaper.path)}</span>
  {#if note}
    <span class="note" data-problem={problem !== null || !supported ? '' : undefined}>{note}</span>
  {/if}
</button>

<style>
  .tile {
    display: flex;
    flex-direction: column;
    width: 100%;
    align-items: stretch;
    gap: 6px;
    padding: 0;
    border: 0;
    background: none;
    text-align: left;
    color: inherit;
    cursor: pointer;
    min-width: 0;
  }

  .screen {
    display: block;
    position: relative;
    width: 100%;
    overflow: hidden;
    border-radius: 6px;
    background: var(--well);
    outline: 1px solid var(--line);
    outline-offset: -1px;
  }

  .tile.selected .screen {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .tile:focus-visible {
    outline: none;
  }

  .tile:focus-visible .screen {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }

  .screen img,
  .screen video {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .faded img {
    opacity: 0.45;
  }

  .blank {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    color: var(--quiet);
  }

  .name,
  .note {
    text-align: left;
  }

  .name {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .note {
    margin-top: -4px;
    color: var(--quiet);
    font-size: 12.5px;
  }

  .note[data-problem] {
    color: var(--danger);
  }
</style>
