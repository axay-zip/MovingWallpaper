import type { Scene, Wallpaper } from './protocol'

/** The scenes that come with the app, with the same defaults as its core. */
export const SCENES: Scene[] = [
  {
    kind: 'clock',
    face: 'digital',
    hours24: null,
    seconds: false,
    date: true,
    place: 'centre',
    size: 0.25,
    backdrop: { kind: 'moving' },
  },
  { kind: 'calendar', week_numbers: false, place: 'left', size: 0.45, backdrop: { kind: 'moving' } },
  { kind: 'pond', follow_mouse: true },
]

/** The library entries of those scenes, for the mock and the tests. */
export function sceneEntries(firstId: number): Wallpaper[] {
  return SCENES.map((scene, i) => ({
    id: firstId + i,
    kind: 'scene',
    path: `scene:${scene.kind}-${firstId + i}`,
    fit: 'fill',
    speed: 1,
    volume: 0,
    scene: { ...scene },
  }))
}
