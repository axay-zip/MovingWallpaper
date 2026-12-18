import { describe, expect, it } from 'vitest'
import { resolveTheme } from './theme'

describe('theme', () => {
  it('theme_follows_system', () => {
    expect(resolveTheme('system', true)).toBe('dark')
    expect(resolveTheme('system', false)).toBe('light')
  })

  it('theme_choice_wins', () => {
    expect(resolveTheme('light', true)).toBe('light')
    expect(resolveTheme('dark', false)).toBe('dark')
  })
})
