// The messages between the window and the core, as `crates/protocol` defines
// them. `mock_matches_protocol` checks the shapes against a sample the Rust
// side writes.

export type Theme = 'system' | 'light' | 'dark'
export type Quality = 'saver' | 'balanced' | 'smooth'
export type Spread = 'separate' | 'same' | 'span'
export type Fit = 'fill' | 'contain' | 'stretch'
export type Reason =
  | 'User'
  | 'Covered'
  | 'AppOpen'
  | 'ListedApp'
  | 'Battery'
  | 'Locked'
  | 'ScreenOff'
  | 'Remote'

export interface Area {
  left: number
  top: number
  right: number
  bottom: number
}

export interface Wallpaper {
  id: number
  kind: string
  path: string
  fit: Fit
  speed: number
  volume: number
  /** Only for kind `scene`. */
  scene?: Scene
}

export type Place =
  | 'top_left'
  | 'top'
  | 'top_right'
  | 'left'
  | 'centre'
  | 'right'
  | 'bottom_left'
  | 'bottom'
  | 'bottom_right'

export type Backdrop = { kind: 'moving' } | { kind: 'colour'; color: number }

export interface ClockOptions {
  face: 'digital' | 'analogue'
  /** `null`: as the system shows the time. */
  hours24: boolean | null
  seconds: boolean
  date: boolean
  place: Place
  size: number
  backdrop: Backdrop
}

export interface CalendarOptions {
  week_numbers: boolean
  place: Place
  size: number
  backdrop: Backdrop
}

export interface PondOptions {
  follow_mouse: boolean
}

export type Scene =
  | ({ kind: 'clock' } & ClockOptions)
  | ({ kind: 'calendar' } & CalendarOptions)
  | ({ kind: 'pond' } & PondOptions)

export interface Settings {
  version: number
  theme: Theme
  quality: Quality
  spread: Spread
  start_with_computer: boolean
  welcome_done: boolean
  set_still: boolean
  pause_full_screen: boolean
  pause_any_app: boolean
  pause_on_battery: boolean
  always_pause_for: string[]
  sound_display: string | null
  library: Wallpaper[]
  /** Display id to wallpaper id. */
  assigned: Record<string, number>
  wallpaper_on: boolean
  same_background_everywhere: boolean
  taskbar: TaskbarSettings
  /** The version of the app that last ran. */
  last_version: string
}

export type Look = 'normal' | 'clear' | 'opaque' | 'acrylic' | 'blur'

export interface Appearance {
  look: Look
  /** 0xAARRGGBB */
  color: number
  line: boolean
}

export interface TaskbarSettings {
  on: boolean
  explorer_part: boolean
  untested_ok: boolean
  desktop: Appearance
  visible_window: Appearance | null
  maximised_window: Appearance | null
  start_open: Appearance | null
  search_open: Appearance | null
  task_view_open: Appearance | null
}

export interface Display {
  id: string
  name: string
  area: Area
  work_area: Area
  refresh: number
  scale: number
  primary: boolean
}

export interface Usage {
  ram: number
  graphics: number
  cpu: number
}

export interface Limits {
  ram_total: number
  ram_free: number
  graphics_total: number | null
  graphics_free: number | null
  shared_memory: boolean
  max_size: [number, number] | null
}

/** Which system the app runs on. */
export type System = 'windows' | 'mac' | 'linux'

export interface State {
  system: System
  settings: Settings
  displays: Display[]
  usage: Usage
  limits: Limits
  /** Display id to why it is paused. */
  paused: Record<string, Reason>
  /** Wallpaper id to a plain message. */
  problems: Record<string, string>
  /** Wallpaper id to the file of its small picture, once it is made. */
  thumbnails: Record<string, string>
  /** Why the still background could not be set, if it could not. */
  still_note: string | null
  taskbar: TaskbarState
  /** The version the app was updated from, until the note is seen. */
  updated_from: string | null
}

/** How the taskbar look is applied on this Windows. */
export type Method = 'accent' | 'explorer_part' | 'not_here'

export type TaskbarStatus =
  | { kind: 'off' }
  | { kind: 'waiting' }
  | { kind: 'on' }
  | { kind: 'needs_explorer_part' }
  | { kind: 'untested' }
  | { kind: 'turned_off'; reason: string }
  | { kind: 'failed'; reason: string }

export interface TaskbarState {
  method: Method
  status: TaskbarStatus
  /** Windows build number. */
  build: number
}

export interface Media {
  width: number
  height: number
  fps: number
  codec: string
  ten_bit: boolean
  file_bytes: number
  kind: string
}

export interface Estimate {
  ram: number
  graphics: number
  measured: boolean
  size: [number, number]
  decoded_by_card: boolean
}

export type Verdict = 'Comfortable' | { Heavy: string[] } | { CannotRun: string }

export interface Inspection {
  media: Media
  estimate: Estimate
  limits: Limits
  hardware: boolean | null
  verdict: Verdict
  can_optimize: boolean
}

export type SettingsPatch = Partial<{
  theme: Theme
  quality: Quality
  spread: Spread
  start_with_computer: boolean
  welcome_done: boolean
  set_still: boolean
  pause_full_screen: boolean
  pause_any_app: boolean
  pause_on_battery: boolean
  always_pause_for: string[]
  sound_display: string | null
  wallpaper_on: boolean
  same_background_everywhere: boolean
  taskbar: TaskbarSettings
}>

export type Request =
  | { type: 'get_state' }
  | { type: 'add_files'; data: string[] }
  | { type: 'remove'; data: number }
  | { type: 'inspect'; data: { id: number; displays: string[] } }
  | { type: 'apply'; data: { id: number; displays: string[]; confirmed: boolean } }
  | { type: 'clear'; data: string[] }
  | { type: 'set_wallpaper'; data: Wallpaper }
  | { type: 'seen_update' }
  | { type: 'set_settings'; data: SettingsPatch }
  | { type: 'pause'; data: boolean }
  | { type: 'optimize'; data: number }
  | { type: 'cancel_optimize' }
  | { type: 'finish_welcome' }
  | { type: 'open_window' }
  | { type: 'quit' }

export type Reply =
  | { type: 'state'; data: State }
  | { type: 'inspection'; data: Inspection }
  | { type: 'done' }
  | { type: 'error'; data: { code: string; message: string } }

export type Push =
  | { type: 'state'; data: State }
  | { type: 'optimize_progress'; data: { id: number; percent: number } }
  | { type: 'show_page'; data: string }
