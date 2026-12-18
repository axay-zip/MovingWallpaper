export type Layout = 'side' | 'stacked' | 'compact'

/** How the welcome page is arranged, from the window's content size divided
 * by the system text scale (1 is 100%): larger text needs the room of a
 * smaller window. */
export function welcomeLayout(width: number, height: number, textScale: number): Layout {
  const scale = Number.isFinite(textScale) && textScale > 0 ? textScale : 1
  if (width / scale >= 760) return 'side'
  if (height / scale >= 560) return 'stacked'
  return 'compact'
}
