import { describe, expect, it } from 'vitest'
import type { ToolsStatus } from '@/lib/bindings'
import {
  bundleForHarness,
  installState,
  installUnsupported,
} from './harness-install-model'

const status = (overrides: Partial<ToolsStatus> = {}): ToolsStatus => ({
  volume: 'v',
  ready: false,
  installing: false,
  dockerRunning: true,
  downloadBytes: 1,
  log: [],
  error: null,
  ...overrides,
})

describe('harness install model', () => {
  it('maps only Claude Code to a bundle and marks Gemini unsupported', () => {
    expect(bundleForHarness('claude-code')).toBe('claudeCode')
    expect(bundleForHarness('codex')).toBeNull()
    expect(installUnsupported('gemini-cli')).toBe(true)
    expect(installUnsupported('claude-code')).toBe(false)
  })

  it('names idle, installing, failed and installed', () => {
    expect(installState(undefined, false)).toBe('unknown')
    expect(installState(status(), false)).toBe('idle')
    expect(installState(status(), true)).toBe('installing')
    expect(installState(status({ installing: true }), false)).toBe('installing')
    expect(installState(status({ error: 'E401' }), false)).toBe('failed')
    expect(installState(status({ ready: true }), false)).toBe('installed')
  })
})
