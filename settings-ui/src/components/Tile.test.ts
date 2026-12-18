import { afterEach, describe, expect, it } from 'vitest'
import { mount, unmount } from 'svelte'
import Tile from './Tile.svelte'
import type { Wallpaper } from '../lib/protocol'

let app: Record<string, unknown> | undefined

afterEach(() => {
  if (app) unmount(app)
  app = undefined
  document.body.innerHTML = ''
})

const wallpaper = (kind = 'video'): Wallpaper => ({
  id: 1,
  kind,
  path: 'C:\\Videos\\Rain.mp4',
  fit: 'fill',
  speed: 1,
  volume: 0,
})

function tile(props: Partial<Record<string, unknown>> = {}) {
  app = mount(Tile, {
    target: document.body,
    props: {
      wallpaper: wallpaper(),
      thumbnail: null,
      preview: null,
      problem: null,
      showing: [],
      selected: false,
      shape: 16 / 9,
      onselect: () => {},
      ...props,
    },
  })
}

describe('Tile', () => {
  it('names the wallpaper by its file', () => {
    tile()
    expect(document.body.textContent).toContain('Rain')
  })

  it('missing_file_tile', () => {
    tile({ problem: 'The file of this wallpaper cannot be found.' })
    expect(document.body.textContent).toContain('The file of this wallpaper cannot be found.')
    expect(document.querySelector('[data-problem]')).not.toBeNull()
  })

  it('unsupported_kind_tile', () => {
    tile({ wallpaper: wallpaper('web') })
    expect(document.body.textContent).toContain('Not supported by this version')
  })

  it('says where it is showing', () => {
    tile({ showing: ['Display 1'] })
    expect(document.body.textContent).toContain('On Display 1')
  })
})
