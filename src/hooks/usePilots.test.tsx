import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { ReactNode } from 'react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderHook, waitFor } from '@testing-library/react'
import { toast } from 'sonner'
import { commands } from '@/lib/tauri-bindings'
import { usePilotAction } from './usePilots'

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() },
}))

type Commands = Record<string, unknown>
const mocked = commands as unknown as Commands

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>
}

describe('usePilotAction', () => {
  let original: unknown

  beforeEach(() => {
    original = mocked.installPilot
    mocked.installPilot = vi.fn(async () => ({
      status: 'error' as const,
      error: 'The install command exited with code 1:\nnpm ERR! 404',
    }))
    vi.mocked(toast.error).mockClear()
  })

  afterEach(() => {
    mocked.installPilot = original
  })

  it('toasts a failure by default, output tail as the description', async () => {
    const { result } = renderHook(() => usePilotAction(), { wrapper })
    result.current.mutate({ pilotId: 'browser', action: 'install' })
    await waitFor(() => expect(toast.error).toHaveBeenCalled())
    expect(toast.error).toHaveBeenCalledWith(
      'The install command exited with code 1:',
      { description: 'npm ERR! 404' }
    )
  })

  it('lets the caller say it differently', async () => {
    const onError = vi.fn()
    const { result } = renderHook(() => usePilotAction(onError), { wrapper })
    result.current.mutate({ pilotId: 'browser', action: 'install' })
    await waitFor(() => expect(onError).toHaveBeenCalled())
    expect(toast.error).not.toHaveBeenCalled()
  })
})
