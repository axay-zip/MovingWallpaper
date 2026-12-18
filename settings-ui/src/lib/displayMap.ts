import type { Display } from './protocol'

export interface Placed {
  display: Display
  /** Percentages of the map, which has the shape `aspect`. */
  left: number
  top: number
  width: number
  height: number
}

/** Places the displays as they are arranged, in a map just large enough for
 * all of them. Negative positions (left of or above the main display) and
 * portrait displays come out as they are. */
export function mapDisplays(displays: Display[]): { aspect: number; placed: Placed[] } {
  if (displays.length === 0) return { aspect: 16 / 9, placed: [] }
  const left = Math.min(...displays.map((d) => d.area.left))
  const top = Math.min(...displays.map((d) => d.area.top))
  const right = Math.max(...displays.map((d) => d.area.right))
  const bottom = Math.max(...displays.map((d) => d.area.bottom))
  const width = Math.max(1, right - left)
  const height = Math.max(1, bottom - top)
  return {
    aspect: width / height,
    placed: displays.map((display) => ({
      display,
      left: ((display.area.left - left) / width) * 100,
      top: ((display.area.top - top) / height) * 100,
      width: ((display.area.right - display.area.left) / width) * 100,
      height: ((display.area.bottom - display.area.top) / height) * 100,
    })),
  }
}
