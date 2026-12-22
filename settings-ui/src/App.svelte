<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { LostCore, type Boot, type Bridge, type Host } from './lib/bridge'
  import Displays from './pages/Displays.svelte'
  import Library from './pages/Library.svelte'
  import Performance from './pages/Performance.svelte'
  import Settings from './pages/Settings.svelte'
  import Taskbar from './pages/Taskbar.svelte'
  import UpdateNote from './components/UpdateNote.svelte'
  import changes from '../../CHANGES.md?raw'
  import Welcome from './pages/Welcome.svelte'
  import type { State } from './lib/protocol'
  import { applyLook, resolveTheme, systemIsDark } from './lib/theme'

  let { bridge, host, boot }: { bridge: Bridge; host: Host; boot: Boot } = $props()

  type Status = 'connecting' | 'ready' | 'lost' | 'failed'
  let status = $state<Status>('connecting')
  let core = $state<State | null>(null)
  let problem = $state('')
  let systemDark = $state(systemIsDark())
  let dragging = $state(false)

  /** Every display paused, and why: the person, or something else. */
  const paused = $derived.by(() => {
    if (!core || core.displays.length === 0) return null
    const reasons = core.displays.map((d) => core!.paused[d.id])
    if (reasons.some((r) => r === undefined)) return null
    return reasons.includes('User') ? 'you' : 'rules'
  })
  // What the window program handed over never changes; read once.
  const start = untrack(() => ({ page: boot.page, theme: boot.theme }))
  const allPages = [
    ['library', 'Library'],
    ['displays', 'Displays'],
    ['performance', 'Performance'],
    ['taskbar', 'Taskbar'],
    ['settings', 'Settings'],
  ] as const
  /** Only Windows has a taskbar to change. */
  const pages = $derived(allPages.filter(([id]) => id !== 'taskbar' || !core || core.system === 'windows'))
  type Page = (typeof allPages)[number][0] | 'welcome'
  const known = (p: string): p is Page => p === 'welcome' || allPages.some(([id]) => id === p)
  let page = $state<Page>(known(start.page) ? start.page : 'library')
  const textScale = untrack(() => boot.textScale ?? 1)

  // Before anything is drawn, so the window never flashes the wrong colours.
  applyLook(start.theme)

  $effect(() => {
    if (core) applyLook(resolveTheme(core.settings.theme, systemDark))
    if (core) document.documentElement.dataset.system = core.system
  })

  async function connect() {
    status = 'connecting'
    try {
      const reply = await bridge.request({ type: 'get_state' })
      if (reply.type === 'state') {
        core = reply.data
        status = 'ready'
      } else if (reply.type === 'error') {
        problem = reply.data.message
        status = 'failed'
      }
    } catch (e) {
      if (e instanceof LostCore) {
        status = 'lost'
      } else {
        problem = 'Something went wrong. Please close the window and open it again.'
        status = 'failed'
      }
    }
  }

  /** A reply with the state replaces the one shown. */
  function take(reply: Awaited<ReturnType<Bridge['request']>>) {
    if (reply.type === 'state') core = reply.data
  }

  async function pause(on: boolean) {
    take(await bridge.request({ type: 'pause', data: on }))
  }

  onMount(() => {
    const stopPush = bridge.onPush((push) => {
      if (push.type === 'state') core = push.data
      if (push.type === 'show_page') page = known(push.data) ? push.data : 'library'
    })
    const stopLost = bridge.onLost(() => (status = 'lost'))
    const stopDrop = host.onDrop((e) => {
      if ('over' in e) {
        dragging = e.over
        return
      }
      dragging = false
      if (e.paths.length > 0 && status === 'ready') {
        void bridge.request({ type: 'add_files', data: e.paths }).then(take)
      }
    })
    const dark = typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)') : null
    const follow = (e: MediaQueryListEvent) => (systemDark = e.matches)
    dark?.addEventListener('change', follow)
    void connect()
    return () => {
      stopPush()
      stopLost()
      stopDrop()
      dark?.removeEventListener('change', follow)
    }
  })
</script>

<div class="app">
  <header class="bar">
    <h1>{boot.name}</h1>
    {#if status === 'ready' && page !== 'welcome'}
      <nav aria-label="Pages">
        {#each pages as [id, label] (id)}
          <button type="button" aria-current={page === id ? 'page' : undefined} onclick={() => (page = id)}>{label}</button>
        {/each}
      </nav>
    {/if}
  </header>

  <main data-page={page} class:page={status === 'ready'}>
    {#if status === 'lost'}
      <section class="notice" role="alert">
        <h2>The window cannot reach the background program</h2>
        <p>It may have been closed. Your wallpaper is not affected by this window.</p>
        <button class="primary" onclick={connect}>Reconnect</button>
      </section>
    {:else if status === 'failed'}
      <section class="notice" role="alert">
        <p>{problem}</p>
        <button onclick={connect}>Try again</button>
      </section>
    {:else if status === 'connecting'}
      <p class="quiet" aria-live="polite">Connecting…</p>
    {:else if core}
      {#if page !== 'welcome'}
        <UpdateNote {bridge} {core} version={__APP_VERSION__} {changes} onstate={(s) => (core = s)} />
      {/if}
      {#if page === 'welcome'}
        <Welcome {bridge} {core} {host} {textScale} onstate={(s) => (core = s)} onlibrary={() => (page = 'library')} />
      {:else if page === 'library'}
        <Library {bridge} {core} fileUrl={host.fileUrl} pickFiles={host.pickFiles} {dragging} onstate={(s) => (core = s)} />
      {:else if page === 'displays'}
        <Displays {bridge} {core} onstate={(s) => (core = s)} />
      {:else if page === 'performance'}
        <Performance {bridge} {core} onstate={(s) => (core = s)} />
      {:else if page === 'taskbar'}
        <Taskbar {bridge} {core} onstate={(s) => (core = s)} />
      {:else}
        <Settings {bridge} {core} onstate={(s) => (core = s)} />
      {/if}
    {/if}
  </main>

  {#if status === 'ready' && core && page !== 'welcome'}
    <footer class="status">
      <span class="state">
        {#if paused === 'you'}Paused{:else if paused === 'rules'}Paused for now{:else}Playing{/if}
      </span>
      <span class="quiet">Memory {Math.round(core.usage.ram / 1024 ** 2)} MB</span>
      <span class="quiet">Processor {core.usage.cpu.toFixed(1)}%</span>
      {#if paused === 'you'}
        <button onclick={() => pause(false)}>Resume</button>
      {:else}
        <button onclick={() => pause(true)}>Pause</button>
      {/if}
    </footer>
  {/if}
</div>
