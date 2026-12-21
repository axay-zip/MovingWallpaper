<script lang="ts">
  import { Plus } from '@lucide/svelte'
  import ApplyPanel from '../components/ApplyPanel.svelte'
  import Tile from '../components/Tile.svelte'
  import type { Bridge } from '../lib/bridge'
  import type { State } from '../lib/protocol'
  import { sendPatch } from '../lib/settings'
  import { SCENE_CHOICES, defaultScene } from '../lib/scenes'

  let {
    bridge,
    core,
    fileUrl,
    pickFiles,
    dragging = false,
    onstate,
  }: {
    bridge: Bridge
    core: State
    /** Turns a file the core named into a URL the page may load. */
    fileUrl: (path: string) => string
    /** Asks Windows which files to add; `null` when cancelled. */
    pickFiles: () => Promise<string[] | null>
    /** Files are being dragged over the window. */
    dragging?: boolean
    onstate?: (s: State) => void
  } = $props()

  let switchProblem = $state('')

  async function setWallpaperOn(on: boolean) {
    switchProblem = ''
    const result = await sendPatch(bridge, { wallpaper_on: on })
    if ('state' in result) onstate?.(result.state)
    else switchProblem = result.error
  }

  let selectedId = $state<number | null>(null)

  const library = $derived(core.settings.library)
  const selected = $derived(library.find((w) => w.id === selectedId) ?? null)
  // Tiles have the shape of the main display, so they look like it.
  const shape = $derived.by(() => {
    const main = core.displays.find((d) => d.primary) ?? core.displays[0]
    if (!main) return 16 / 9
    const ratio = (main.area.right - main.area.left) / (main.area.bottom - main.area.top)
    return Number.isFinite(ratio) && ratio > 0 ? ratio : 16 / 9
  })

  const showing = (id: number) =>
    core.displays.filter((d) => core.settings.assigned[d.id] === id).map((d) => d.name)

  let choosingScene = $state(false)

  async function addScene(kind: (typeof SCENE_CHOICES)[number][0]) {
    choosingScene = false
    const reply = await bridge.request({ type: 'add_scene', data: defaultScene(kind) })
    if (reply.type === 'state') onstate?.(reply.data)
  }

  async function add() {
    const files = await pickFiles()
    if (files && files.length > 0) await bridge.request({ type: 'add_files', data: files })
  }
</script>

<div class="library" class:with-panel={selected !== null}>
  <section class="shelf" aria-labelledby="library-title">
    <div class="head">
      <h2 id="library-title">Library</h2>
      <label class="switch">
        <input type="checkbox" checked={core.settings.wallpaper_on} onchange={(e) => setWallpaperOn(e.currentTarget.checked)} />
        <span>Moving wallpaper</span>
      </label>
      {#if library.length > 0}
        <button type="button" onclick={add}><Plus size={16} aria-hidden="true" />Add videos or GIFs</button>
      {/if}
      <button type="button" aria-expanded={choosingScene} onclick={() => (choosingScene = !choosingScene)}>
        <Plus size={16} aria-hidden="true" />Add a scene
      </button>
    </div>
    {#if choosingScene}
      <ul class="scenes" aria-label="Scenes the app draws itself">
        {#each SCENE_CHOICES as [kind, name, about] (kind)}
          <li>
            <button type="button" onclick={() => addScene(kind)}>{name}</button>
            <span class="quiet">{about}</span>
          </li>
        {/each}
      </ul>
    {/if}

    {#if switchProblem}<p class="problem" role="alert">{switchProblem}</p>{/if}
    {#if !core.settings.wallpaper_on}
      <p class="quiet">The moving wallpaper is off; your own background shows. The taskbar look can stay on.</p>
    {/if}

    {#if library.length === 0}
      <div class="empty">
        <h3>Your library is empty</h3>
        <p>Add a video or GIF to use it as your wallpaper. Files stay where they are; nothing is copied.</p>
        <button type="button" class="primary" onclick={add}>Add videos or GIFs</button>
        <p class="quiet">Or drag files onto this window.</p>
      </div>
    {:else}
      <ul class="grid" style:--shape={shape}>
        {#each library as w (w.id)}
          <li>
            <Tile
              wallpaper={w}
              thumbnail={core.thumbnails[w.id] ? fileUrl(core.thumbnails[w.id]) : null}
              preview={w.kind === 'scene' ? null : fileUrl(w.path)}
              problem={core.problems[w.id] ?? null}
              showing={showing(w.id)}
              selected={w.id === selectedId}
              {shape}
              onselect={() => (selectedId = w.id === selectedId ? null : w.id)}
            />
          </li>
        {/each}
      </ul>
    {/if}

    {#if dragging}
      <div class="drop" aria-live="polite">Drop to add to your library</div>
    {/if}
  </section>

  {#if selected}
    <aside class="side">
      <ApplyPanel {bridge} {core} wallpaper={selected} />
    </aside>
  {/if}
</div>

<style>
  .library {
    display: grid;
    grid-template-columns: 1fr;
    min-height: 100%;
  }

  .library.with-panel {
    grid-template-columns: minmax(0, 1fr) minmax(300px, 380px);
  }

  .shelf {
    position: relative;
    padding: 20px 24px 32px;
    min-width: 0;
  }

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 16px;
  }

  .scenes {
    list-style: none;
    margin: 0 0 16px;
    padding: 12px;
    display: grid;
    gap: 8px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--surface);
  }

  .scenes li {
    display: flex;
    align-items: baseline;
    gap: 12px;
  }

  .switch {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin-right: auto;
    margin-left: 16px;
  }

  h2 {
    margin: 0;
    font-size: 20px;
    font-weight: 600;
  }

  .head button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .grid {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    /* Wide displays give wide tiles: fewer per row. */
    grid-template-columns: repeat(auto-fill, minmax(calc(130px * min(var(--shape), 2.4)), 1fr));
    gap: 20px 16px;
  }

  .empty {
    max-width: 30rem;
    padding: 40px 0;
  }

  .empty h3 {
    margin: 0 0 6px;
    font-size: 16px;
  }

  .empty p {
    margin: 0 0 16px;
  }

  .quiet {
    color: var(--quiet);
  }

  .drop {
    position: absolute;
    inset: 8px;
    display: grid;
    place-items: center;
    border: 2px dashed var(--accent);
    border-radius: 8px;
    background: color-mix(in srgb, var(--bg) 85%, transparent);
    font-weight: 600;
  }

  .side {
    padding: 20px 24px 32px;
    border-left: 1px solid var(--line);
    background: var(--surface);
    overflow-y: auto;
  }

  @media (max-width: 760px) {
    .library.with-panel {
      grid-template-columns: 1fr;
    }

    .side {
      border-left: 0;
      border-top: 1px solid var(--line);
    }
  }
</style>
