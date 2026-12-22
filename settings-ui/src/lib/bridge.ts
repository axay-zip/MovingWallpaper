import type { Push, Reply, Request } from './protocol'

/** How the window talks to the core. */
export interface Bridge {
  /** Sends a request. Rejects with `LostCore` when the core cannot be reached. */
  request(r: Request): Promise<Reply>
  /** Hears what the core sends unasked. Returns a function that stops it. */
  onPush(f: (p: Push) => void): () => void
  /** Hears that the core went away. Returns a function that stops it. */
  onLost(f: () => void): () => void
}

/** What only the real window can do. */
export interface Host {
  /** Turns a file the core named into a URL the page may load. */
  fileUrl(path: string): string
  /** Asks the person which videos or GIFs to add; `null` when cancelled. */
  pickFiles(): Promise<string[] | null>
  /** Hears files dragged over (`over`) and dropped (`paths`). */
  onDrop(f: (e: { paths: string[] } | { over: boolean }) => void): () => void
  /** Closes the window. */
  closeWindow(): Promise<void>
  /** Hears the person close the window; the window closes after `f`. */
  onClose(f: () => Promise<void> | void): () => void
}

/** The core cannot be reached: it is not running, or it has just quit. */
export class LostCore extends Error {
  constructor() {
    super('The background program cannot be reached.')
  }
}

/** What the window program hands the page before it is shown. */
export interface Boot {
  name: string
  theme: 'light' | 'dark'
  page: string
  /** Windows' text size, 1 for 100%. */
  textScale?: number
}

/** The bridge of the real window: one Tauri command and two events. */
export async function tauriBridge(): Promise<Bridge> {
  const { invoke } = await import('@tauri-apps/api/core')
  const { listen } = await import('@tauri-apps/api/event')
  const subscribe = <T>(event: string, f: (payload: T) => void) => {
    let stop: (() => void) | undefined
    let stopped = false
    void listen<T>(event, (e) => f(e.payload)).then((s) => {
      if (stopped) s()
      else stop = s
    })
    return () => {
      stopped = true
      stop?.()
    }
  }
  return {
    async request(r) {
      try {
        return JSON.parse(await invoke<string>('bridge', { message: JSON.stringify(r) }))
      } catch (e) {
        if (e === 'lost') throw new LostCore()
        throw e
      }
    },
    onPush: (f) => subscribe<string>('push', (text) => f(JSON.parse(text))),
    onLost: (f) => subscribe<null>('lost', () => f()),
  }
}

/** The real window: files through Tauri's asset protocol, which allows only
 * those the core has named, and the system's own file picker. */
export async function tauriHost(): Promise<Host> {
  const { convertFileSrc } = await import('@tauri-apps/api/core')
  const { open } = await import('@tauri-apps/plugin-dialog')
  const { getCurrentWebview } = await import('@tauri-apps/api/webview')
  const { getCurrentWindow } = await import('@tauri-apps/api/window')
  return {
    closeWindow: () => getCurrentWindow().close(),
    // Closing by the window's own button is handled by the window program,
    // which tells the core before the window goes.
    onClose: () => () => {},
    fileUrl: (path) => convertFileSrc(path),
    async pickFiles() {
      const picked = await open({
        multiple: true,
        directory: false,
        title: 'Add videos or GIFs',
        filters: [{ name: 'Videos and GIFs', extensions: ['mp4', 'm4v', 'mov', 'mkv', 'webm', 'wmv', 'avi', 'gif'] }],
      })
      if (picked === null) return null
      return Array.isArray(picked) ? picked : [picked]
    },
    onDrop(f) {
      let stop: (() => void) | undefined
      let stopped = false
      void getCurrentWebview()
        .onDragDropEvent((e) => {
          const p = e.payload
          if (p.type === 'enter' || p.type === 'over') f({ over: true })
          else if (p.type === 'leave') f({ over: false })
          else if (p.type === 'drop') f({ paths: p.paths })
        })
        .then((s) => {
          if (stopped) s()
          else stop = s
        })
      return () => {
        stopped = true
        stop?.()
      }
    },
  }
}
