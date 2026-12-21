import type { Scene } from './protocol'

/** A new scene with the same defaults as the app's own. */
export function defaultScene(kind: Scene['kind']): Scene {
  switch (kind) {
    case 'clock':
      return {
        kind,
        face: 'digital',
        hours24: null,
        seconds: false,
        date: true,
        place: 'centre',
        size: 0.25,
        backdrop: { kind: 'hills' },
      }
    case 'calendar':
      return { kind, week_numbers: false, place: 'centre', size: 0.35, backdrop: { kind: 'hills' } }
    case 'hills':
      return { kind, follow_mouse: true, light: true }
  }
}

export const SCENE_CHOICES: [Scene['kind'], string, string][] = [
  ['clock', 'Clock', 'Digital or with hands, in your own time format'],
  ['calendar', 'Calendar', 'This month, with today marked'],
  ['hills', 'Moving hills', 'The hills shift a little with the mouse'],
]
