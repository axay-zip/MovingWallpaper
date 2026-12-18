import type { Theme } from './protocol'

export type Look = 'light' | 'dark'

/** The look of the window: the person's choice, or the system's. */
export function resolveTheme(choice: Theme, systemDark: boolean): Look {
  if (choice === 'light' || choice === 'dark') return choice
  return systemDark ? 'dark' : 'light'
}

/** Whether Windows is set to dark apps right now. */
export function systemIsDark(): boolean {
  return typeof matchMedia === 'function' && matchMedia('(prefers-color-scheme: dark)').matches
}

/** Puts the look on the page; the colours follow from it in `app.css`. */
export function applyLook(look: Look): void {
  document.documentElement.dataset.theme = look
}
