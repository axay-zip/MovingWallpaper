import { describe, expect, it } from 'vitest'
import sample from './protocol-sample.json'
import { mockState, mockInspection } from './mock'

/** Objects whose keys are ids, not field names: only their values count. */
const MAPS = ['$.paused', '$.problems', '$.thumbnails', '$.settings.assigned']

/** The shape of a value: object keys and value kinds, not the values. A
 * `null` in the sample stands for an optional value of any kind. */
function shapeDifferences(expected: unknown, actual: unknown, at = '$'): string[] {
  if (expected === null) return []
  if (MAPS.includes(at)) {
    const first = (o: unknown) => Object.values(o as Record<string, unknown>)[0]
    if (typeof actual !== 'object' || actual === null) return [`${at}: expected an object`]
    const [e, a] = [first(expected), first(actual)]
    return e === undefined || a === undefined ? [] : shapeDifferences(e, a, `${at}[key]`)
  }
  if (Array.isArray(expected)) {
    if (!Array.isArray(actual)) return [`${at}: expected a list`]
    if (expected.length === 0 || actual.length === 0) return []
    return shapeDifferences(expected[0], actual[0], `${at}[0]`)
  }
  if (typeof expected === 'object') {
    if (typeof actual !== 'object' || actual === null || Array.isArray(actual)) {
      return [`${at}: expected an object`]
    }
    const e = expected as Record<string, unknown>
    const a = actual as Record<string, unknown>
    const missing = Object.keys(e).filter((k) => !(k in a)).map((k) => `${at}.${k}: missing`)
    const extra = Object.keys(a).filter((k) => !(k in e)).map((k) => `${at}.${k}: not in the protocol`)
    const inner = Object.keys(e)
      .filter((k) => k in a)
      .flatMap((k) => shapeDifferences(e[k], a[k], `${at}.${k}`))
    return [...missing, ...extra, ...inner]
  }
  if (actual === null) return []
  return typeof expected === typeof actual ? [] : [`${at}: expected a ${typeof expected}`]
}

describe('mock', () => {
  it('mock_matches_protocol', () => {
    expect(shapeDifferences(sample.state, mockState())).toEqual([])
    // A verdict is one of three forms; the mock's must match one of them.
    const { verdict, ...inspection } = mockInspection()
    const { verdict: _, ...expected } = sample.inspection
    expect(shapeDifferences(expected, inspection)).toEqual([])
    expect(sample.verdicts.some((v) => shapeDifferences(v, verdict).length === 0)).toBe(true)
    expect(sample.verdicts).toContainEqual('Comfortable')
  })

  it('the shape check notices a difference', () => {
    expect(shapeDifferences({ a: 1, b: { c: 'x' } }, { a: 'one', b: {} })).toEqual([
      '$.a: expected a number',
      '$.b.c: missing',
    ])
    expect(shapeDifferences({ settings: { assigned: { d1: 3 } } }, { settings: { assigned: { x: 'y' } } })).toEqual([
      '$.settings.assigned[key]: expected a number',
    ])
  })
})
