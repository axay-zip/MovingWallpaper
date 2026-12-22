import { describe, expect, it } from 'vitest'
import { NOT_REPORTED, aboutSize, codecName, freeOf, isSupported, nameOf } from './format'

const MB = 1024 ** 2
const GB = 1024 ** 3

describe('format', () => {
  it('sizes_say_about', () => {
    expect(aboutSize(348 * MB)).toBe('about 348 MB')
    expect(aboutSize(1.2 * GB)).toBe('about 1.2 GB')
    expect(aboutSize(355.8 * MB)).toBe('about 356 MB')
    expect(aboutSize(0.3 * MB)).toBe('less than 1 MB')
  })

  it('unknown_is_not_reported', () => {
    expect(freeOf(null)).toBe(NOT_REPORTED)
    expect(NOT_REPORTED).toBe('Not reported by this system')
    expect(freeOf(9 * GB)).toBe('of 9.0 GB free')
  })

  it('scenes have names of their own', () => {
    expect(nameOf('scene:clock-3')).toBe('Lantern clock')
    expect(nameOf('scene:calendar-12')).toBe('Sea calendar')
    expect(nameOf('scene:pond-4')).toBe('Koi pond')
    expect(nameOf('scene:hills-1')).toBe('Koi pond')
    expect(isSupported('scene')).toBe(true)
  })

  it('names come from the file', () => {
    expect(nameOf('C:\\Videos\\Rain at night.mp4')).toBe('Rain at night')
    expect(nameOf('/home/x/clip.gif')).toBe('clip')
    expect(codecName('h264')).toBe('H.264')
    expect(codecName('other')).toBe('another format')
  })
})
