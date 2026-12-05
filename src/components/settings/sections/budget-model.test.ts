import { describe, expect, it } from 'vitest'
import { capsFrom, parseCap } from './budget-model'

describe('budget-model', () => {
  it('reads whole token counts, with separators', () => {
    expect(parseCap('5000000')).toBe(5_000_000)
    expect(parseCap('5,000,000')).toBe(5_000_000)
    expect(parseCap(' 10 000 ')).toBe(10_000)
  })

  it('refuses zero, fractions, words and absurd caps', () => {
    for (const text of ['0', '-5', '1.5', 'lots', '', '5000000000']) {
      expect(parseCap(text)).toBeNull()
    }
  })

  it('saves only when both caps are valid', () => {
    expect(capsFrom('100', '300')).toEqual({ runTokens: 100, treeTokens: 300 })
    expect(capsFrom('100', '0')).toBeNull()
  })
})
