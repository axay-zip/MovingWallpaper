// Numbers and names as people read them.

const MB = 1024 ** 2
const GB = 1024 ** 3

export const NOT_REPORTED = 'Not reported by this system'

/** A size given as an estimate: "about 348 MB", "about 1.2 GB". */
export function aboutSize(bytes: number): string {
  if (bytes < MB) return 'less than 1 MB'
  return `about ${size(bytes)}`
}

/** A size as it is: "348 MB", "32.0 GB". */
export function size(bytes: number): string {
  if (bytes >= GB) return `${(bytes / GB).toFixed(1)} GB`
  return `${Math.round(bytes / MB)} MB`
}

/** What is free, or that the system does not say. */
export function freeOf(bytes: number | null): string {
  return bytes === null ? NOT_REPORTED : `of ${size(bytes)} free`
}

/** The name of a wallpaper: its file name without the folder or extension. */
const SCENE_NAMES: Record<string, string> = {
  clock: 'Lantern clock',
  calendar: 'Sea calendar',
  pond: 'Koi pond',
  // Its name in an earlier version.
  hills: 'Koi pond',
}

export function nameOf(path: string): string {
  if (path.startsWith('scene:')) {
    const word = path.slice(6).replace(/-\d+$/, '')
    return SCENE_NAMES[word] ?? 'Scene'
  }
  const file = path.split(/[\\/]/).pop() ?? path
  const dot = file.lastIndexOf('.')
  return dot > 0 ? file.slice(0, dot) : file
}

const CODECS: Record<string, string> = {
  h264: 'H.264',
  hevc: 'HEVC',
  vp9: 'VP9',
  av1: 'AV1',
  mpeg2: 'MPEG-2',
  gif: 'GIF',
}

export function codecName(codec: string): string {
  return CODECS[codec] ?? 'another format'
}

/** Kinds this version can play. */
export function isSupported(kind: string): boolean {
  return kind === 'video' || kind === 'gif' || kind === 'scene'
}
