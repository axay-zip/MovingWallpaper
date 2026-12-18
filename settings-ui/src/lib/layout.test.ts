import { describe, expect, it } from 'vitest'
import { welcomeLayout } from './layout'

describe('welcome layout', () => {
  // The plan's table: the window's content size at 100% text.
  it.each([
    ['Desktop 1080p', 1120, 720, 'side'],
    ['Ultrawide', 1120, 720, 'side'],
    ['Older laptop', 820, 504, 'side'],
    ['Small tablet', 614, 440, 'compact'],
    ['Portrait', 648, 900, 'stacked'],
    ['720p at 150%', 512, 400, 'compact'],
  ] as const)('%s', (_, width, height, layout) => {
    expect(welcomeLayout(width, height, 1)).toBe(layout)
  })

  it('large_text_changes_layout', () => {
    expect(welcomeLayout(1120, 720, 1.5)).toBe('compact')
    expect(welcomeLayout(1120, 900, 1.5)).toBe('stacked')
  })

  it('a senseless text scale counts as 100%', () => {
    expect(welcomeLayout(1120, 720, 0)).toBe('side')
    expect(welcomeLayout(1120, 720, Number.NaN)).toBe('side')
  })
})
