<script lang="ts" module>
  /** The list items under `## <version>` in CHANGES.md. */
  export function changesFor(changes: string, version: string): string[] {
    const lines = changes.split(/\r?\n/)
    const start = lines.findIndex((l) => l.trim() === `## ${version}`)
    if (start < 0) return []
    const items: string[] = []
    for (const line of lines.slice(start + 1)) {
      if (line.startsWith('## ')) break
      if (line.startsWith('- ')) items.push(line.slice(2).trim())
      else if (line.startsWith('  ') && items.length > 0) items[items.length - 1] += ' ' + line.trim()
    }
    return items
  }
</script>

<script lang="ts">
  import type { Bridge } from '../lib/bridge'
  import type { State } from '../lib/protocol'

  let {
    bridge,
    core,
    version,
    changes,
    onstate,
  }: { bridge: Bridge; core: State; version: string; changes: string; onstate: (s: State) => void } = $props()

  const items = $derived(changesFor(changes, version))

  async function seen() {
    const reply = await bridge.request({ type: 'seen_update' })
    if (reply.type === 'state') onstate(reply.data)
  }
</script>

{#if core.updated_from}
  <section class="update" aria-labelledby="update-title">
    <h2 id="update-title">Updated to version {version}</h2>
    {#if items.length > 0}
      <ul>
        {#each items as item (item)}<li>{item}</li>{/each}
      </ul>
    {/if}
    <button type="button" onclick={seen}>Got it</button>
  </section>
{/if}

<style>
  .update {
    margin: 16px 24px 0;
    padding: 12px 16px;
    border: 1px solid var(--line);
    border-left: 3px solid var(--accent);
    border-radius: 6px;
    background: var(--surface);
  }

  h2 {
    margin: 0 0 6px;
    font-size: 15px;
    font-weight: 600;
  }

  ul {
    margin: 0 0 10px;
    padding-left: 20px;
  }
</style>
