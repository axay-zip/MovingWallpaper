<script lang="ts">
  import { onMount } from 'svelte'
  import Mark from '../components/Mark.svelte'
  import type { Bridge, Host } from '../lib/bridge'
  import { SettingsEditor } from '../lib/editor.svelte'
  import { size } from '../lib/format'
  import { welcomeLayout } from '../lib/layout'
  import type { State } from '../lib/protocol'

  let {
    bridge,
    core,
    host,
    textScale,
    onstate,
    onlibrary,
  }: {
    bridge: Bridge
    core: State
    host: Host
    /** Windows' text size, 1 for 100%. */
    textScale: number
    onstate: (s: State) => void
    onlibrary: () => void
  } = $props()

  const editor = new SettingsEditor(() => bridge, () => core, (s) => onstate(s))
  const calm = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches

  let width = $state(typeof innerWidth === 'number' ? innerWidth : 1120)
  let height = $state(typeof innerHeight === 'number' ? innerHeight : 720)
  // A moment of the mark, then the page; never when motion is unwanted.
  let splash = $state(!calm)
  let finished = false
  let keep: HTMLButtonElement | undefined = $state()

  const layout = $derived(welcomeLayout(width, height, textScale))
  const main = $derived(core.displays.find((d) => d.primary) ?? core.displays[0])
  const shape = $derived(main ? (main.area.right - main.area.left) / Math.max(1, main.area.bottom - main.area.top) : 16 / 9)
  const live = $derived.by(() => {
    const id = main ? core.settings.assigned[main.id] : undefined
    return core.settings.library.find((w) => w.id === id) ?? null
  })
  const thumbnail = $derived(live && core.thumbnails[live.id] ? host.fileUrl(core.thumbnails[live.id]) : null)

  async function finish() {
    if (finished) return
    finished = true
    await bridge.request({ type: 'finish_welcome' }).catch(() => {})
  }

  async function keepIt() {
    await finish()
    await host.closeWindow()
  }

  async function chooseAnother() {
    await finish()
    onlibrary()
  }

  onMount(() => {
    // Without scrolling: a small window would hide the preview.
    keep?.focus({ preventScroll: true })
    const timer = splash ? setTimeout(() => (splash = false), 1000) : undefined
    const resize = () => {
      width = innerWidth
      height = innerHeight
    }
    addEventListener('resize', resize)
    // Closing the window any other way counts as keeping the wallpaper.
    const stopClose = host.onClose(finish)
    return () => {
      clearTimeout(timer)
      removeEventListener('resize', resize)
      stopClose()
    }
  })
</script>

<div class="welcome {layout}">
  <div class="preview" data-preview style:aspect-ratio={shape} style:--shape={shape}>
    {#if live && !calm && live.kind === 'video'}
      <video src={host.fileUrl(live.path)} poster={thumbnail ?? undefined} muted autoplay loop playsinline></video>
    {:else if live && !calm && live.kind === 'gif'}
      <img src={host.fileUrl(live.path)} alt="" />
    {:else if thumbnail}
      <img src={thumbnail} alt="" />
    {/if}
  </div>

  <div class="words">
    <h2>Your wallpaper is live</h2>
    <p class="lead">
      It pauses by itself when an app fills the screen, and uses almost nothing while paused.
    </p>
    <p class="use">
      Using {size(core.usage.ram)} of memory and {size(core.usage.graphics)} of graphics memory right now.
    </p>

    <div class="switches">
      <label class="choice">
        <input
          type="checkbox"
          checked={editor.s.start_with_computer}
          onchange={(e) => editor.set('start_with_computer', e.currentTarget.checked)}
        />
        <span class="label">Start with the computer</span>
      </label>
      <label class="choice">
        <input
          type="checkbox"
          checked={editor.s.pause_any_app}
          onchange={(e) => editor.set('pause_any_app', e.currentTarget.checked)}
        />
        <span class="label">Pause when any app is open</span>
      </label>
    </div>
    {#if editor.problem}<p class="problem" role="alert">{editor.problem}</p>{/if}

    <div class="buttons">
      <button type="button" onclick={chooseAnother}>Choose another</button>
      <button type="button" class="primary" bind:this={keep} onclick={keepIt}>Keep this wallpaper</button>
    </div>
  </div>

  {#if splash}
    <div class="splash" data-splash aria-hidden="true"><Mark size={96} /></div>
  {/if}
</div>

<style>
  .welcome {
    position: relative;
    display: grid;
    gap: 28px;
    height: 100%;
    padding: 28px;
    box-sizing: border-box;
    overflow: auto;
  }

  .side {
    grid-template-columns: minmax(0, 1.4fr) minmax(280px, 1fr);
    align-items: center;
  }

  /* A column: a grid sizes its rows before a shape-kept preview has a height. */
  .stacked,
  .compact {
    display: flex;
    flex-direction: column;
  }

  .stacked .preview,
  .compact .preview {
    flex: none;
  }

  .compact {
    gap: 18px;
    padding: 18px;
  }

  .preview {
    position: relative;
    width: 100%;
    max-height: 100%;
    margin: 0 auto;
    overflow: hidden;
    border-radius: 8px;
    background: var(--well);
    /* A thin bezel: it is a screen. */
    box-shadow: 0 0 0 6px var(--surface), 0 0 0 7px var(--line);
  }

  .stacked .preview {
    /* As large as the width and about half the height allow. */
    width: min(100%, calc(46vh * var(--shape)));
    max-height: none;
  }

  .compact .preview {
    width: 260px;
    max-width: calc(100% - 12px);
    max-height: none;
    margin: 6px 0 0 6px;
  }

  .preview video,
  .preview img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .words {
    display: flex;
    flex-direction: column;
    gap: 12px;
    max-width: 30rem;
  }

  h2 {
    margin: 0;
    font-family: 'Segoe UI Variable Display', 'Segoe UI', system-ui, sans-serif;
    font-size: 30px;
    line-height: 1.15;
    font-weight: 600;
  }

  .compact h2 {
    font-size: 24px;
  }

  p {
    margin: 0;
  }

  .lead {
    font-size: 15px;
  }

  .use {
    color: var(--quiet);
    font-variant-numeric: tabular-nums;
  }

  .switches {
    display: grid;
    gap: 2px;
    padding: 8px 0;
    border-top: 1px solid var(--line);
    border-bottom: 1px solid var(--line);
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    justify-content: flex-end;
    margin-top: 4px;
  }

  .buttons button {
    padding: 8px 16px;
  }

  .splash {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: var(--bg);
    animation: fade 250ms ease-in 750ms forwards;
  }

  @keyframes fade {
    to {
      opacity: 0;
    }
  }
</style>
