// Stands in for the core in tests and in a plain browser (`npm run dev`),
// with placeholder data only.
import { type Bridge, type Host, LostCore } from './bridge'
import type { Inspection, Push, Reply, Request, State } from './protocol'

const GB = 1024 ** 3
const MB = 1024 ** 2

export function mockState(): State {
  const area = { left: 0, top: 0, right: 1920, bottom: 1080 }
  return {
    settings: {
      version: 1,
      theme: 'system',
      quality: 'balanced',
      spread: 'separate',
      start_with_computer: true,
      welcome_done: true,
      set_still: true,
      pause_full_screen: true,
      pause_any_app: false,
      pause_on_battery: false,
      always_pause_for: ['game.exe'],
      sound_display: 'display-1',
      library: [
        { id: 1, kind: 'video', path: 'C:\\Videos\\waves.mp4', fit: 'fill', speed: 1, volume: 0 },
        { id: 2, kind: 'gif', path: 'C:\\Videos\\stars.gif', fit: 'contain', speed: 1, volume: 0 },
      ],
      assigned: { 'display-1': 1 },
      wallpaper_on: true,
      same_background_everywhere: false,
      last_version: '0.1.0',
      taskbar: {
        on: false,
        explorer_part: false,
        untested_ok: false,
        desktop: { look: 'clear', color: 0, line: true },
        visible_window: null,
        maximised_window: null,
        start_open: null,
        search_open: null,
        task_view_open: null,
      },
    },
    displays: [
      {
        id: 'display-1',
        name: 'Display 1',
        area,
        work_area: { ...area, bottom: 1032 },
        refresh: 60,
        scale: 1,
        primary: true,
      },
    ],
    usage: { ram: 38 * MB, graphics: 120 * MB, cpu: 0.2 },
    limits: {
      ram_total: 16 * GB,
      ram_free: 9 * GB,
      graphics_total: 8 * GB,
      graphics_free: 6 * GB,
      shared_memory: false,
      max_size: [4096, 4096],
    },
    paused: {},
    problems: {},
    thumbnails: {},
    still_note: null,
    updated_from: null,
    taskbar: { method: 'accent', status: { kind: 'failed', reason: 'An example reason.' }, build: 19045 },
  }
}

export function mockInspection(): Inspection {
  return {
    media: {
      width: 3840,
      height: 2160,
      fps: 30,
      codec: 'h264',
      ten_bit: false,
      file_bytes: 48 * MB,
      kind: 'video',
    },
    estimate: { ram: 39 * MB, graphics: 356 * MB, measured: true, size: [3840, 2160], decoded_by_card: true },
    limits: mockState().limits,
    hardware: true,
    verdict: 'Comfortable',
    can_optimize: true,
  }
}

export interface MockBridge extends Bridge {
  /** Every request so far, oldest first. */
  requests: Request[]
  setReachable(on: boolean): void
  /** The core quits while the window is open. */
  loseCore(): void
  push(p: Push): void
}

export function mockBridge({
  reachable,
  state = mockState(),
  inspection = mockInspection(),
  refuseSettings = false,
}: {
  reachable: boolean
  state?: State
  inspection?: Inspection
  /** Every settings change is refused, as a core that cannot save would. */
  refuseSettings?: boolean
}): MockBridge {
  let up = reachable
  const requests: Request[] = []
  const pushes = new Set<(p: Push) => void>()
  const lost = new Set<() => void>()
  const reply = (r: Reply) => Promise.resolve(r)
  return {
    requests,
    request(r) {
      if (!up) return Promise.reject(new LostCore())
      requests.push(r)
      switch (r.type) {
        case 'set_settings':
          if (refuseSettings) {
            return reply({ type: 'error', data: { code: 'failed', message: 'The settings could not be saved.' } })
          }
          state.settings = { ...state.settings, ...r.data } as State['settings']
          return reply({ type: 'state', data: structuredClone(state) })
        case 'add_scene': {
          const id = Math.max(0, ...state.settings.library.map((w) => w.id)) + 1
          state.settings.library = [
            ...state.settings.library,
            { id, kind: 'scene', path: `scene:${r.data.kind}-${id}`, fit: 'fill', speed: 1, volume: 0, scene: r.data },
          ]
          return reply({ type: 'state', data: structuredClone(state) })
        }
        case 'set_wallpaper':
          state.settings.library = state.settings.library.map((w) => (w.id === r.data.id ? r.data : w))
          return reply({ type: 'state', data: state })
        case 'seen_update':
          state.updated_from = null
          return reply({ type: 'state', data: structuredClone(state) })
        case 'get_state':
        case 'apply':
        case 'add_files':
          return reply({ type: 'state', data: state })
        case 'inspect':
          return reply({ type: 'inspection', data: inspection })
        default:
          return reply({ type: 'done' })
      }
    },
    onPush(f) {
      pushes.add(f)
      return () => pushes.delete(f)
    },
    onLost(f) {
      lost.add(f)
      return () => lost.delete(f)
    },
    setReachable(on) {
      up = on
    },
    loseCore() {
      up = false
      lost.forEach((f) => f())
    },
    push(p) {
      pushes.forEach((f) => f(p))
    },
  }
}

export interface MockHost extends Host {
  /** Files dropped on the window. */
  drop(paths: string[]): void
  /** The person closes the window. */
  close(): void
  /** The page closed the window itself. */
  closed: boolean
}

export function mockHost(picked: string[] | null = null): MockHost {
  const listeners = new Set<(e: { paths: string[] } | { over: boolean }) => void>()
  const closing = new Set<() => Promise<void> | void>()
  return {
    closed: false,
    async closeWindow() {
      this.closed = true
    },
    onClose(f) {
      closing.add(f)
      return () => closing.delete(f)
    },
    close() {
      closing.forEach((f) => void f())
    },
    fileUrl: (path) => `file:${path}`,
    pickFiles: async () => picked,
    onDrop(f) {
      listeners.add(f)
      return () => listeners.delete(f)
    },
    drop(paths) {
      listeners.forEach((f) => f({ paths }))
    },
  }
}
