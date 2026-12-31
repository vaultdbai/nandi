/**
 * "Get your computer ready": the core's read-only check of this computer
 * (`check_machine`), polled while a checklist is open, and Start Docker.
 * One query feeds Settings › This computer, the onboarding step, the Home
 * item and the agent page's "Agents need Docker to act". Phase 2: the one
 * go-ahead (`get_computer_ready`, live on `machine://ready`) and "Start
 * Docker when Nandi opens" (a portable setting).
 */
import { useEffect, useRef } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import { MACHINE_POLL_MS } from '@/components/machine/machine-model'
import { client } from '@/lib/client'
import type { MachineReport, ReadyProgress, ReadyStep } from '@/lib/bindings'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'
import { useWindowActive } from '@/hooks/useWindowActive'
import { plainError, toastError } from '@/lib/toast-error'

export const machineQueryKeys = {
  report: ['machine', 'report'] as const,
  ready: ['machine', 'ready'] as const,
  settings: ['machine', 'settings'] as const,
  containers: ['machine', 'containers'] as const,
}

/**
 * `poll`: re-check every 30 s while a checklist is open and the window is
 * in front (minimised or behind others, it pauses; coming back checks at
 * once)
 */
export function useMachineReport({ poll = false }: { poll?: boolean } = {}) {
  const queryClient = useQueryClient()
  const active = useWindowActive()
  const wasActive = useRef(active)
  useEffect(() => {
    if (poll && active && !wasActive.current)
      void queryClient.invalidateQueries({ queryKey: machineQueryKeys.report })
    wasActive.current = active
  }, [poll, active, queryClient])
  return useClientQuery(
    machineQueryKeys.report,
    () => client.checkMachine(false),
    {
      refetchInterval: poll && active ? MACHINE_POLL_MS : false,
      staleTime: 30_000,
      retry: false,
    }
  )
}

/** Check again: re-runs the slower checks too */
export function useCheckMachineAgain() {
  const queryClient = useQueryClient()
  return useClientMutation(() => client.checkMachine(true), {
    onSuccess: (report: MachineReport) =>
      queryClient.setQueryData(machineQueryKeys.report, report),
  })
}

/** Starts Docker Desktop, then the polling notices when it answers */
export function useStartDocker() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  return useClientMutation(() => client.startDocker(), {
    onSuccess: () =>
      void queryClient.invalidateQueries({ queryKey: machineQueryKeys.report }),
    onError: error =>
      toastError(error, t('machine.startFailed', { error: plainError(error) })),
  })
}

/** How "Get your computer ready" is going, kept live by `machine://ready` */
export function useComputerReady() {
  const queryClient = useQueryClient()
  useEffect(() => {
    const subscription = client.subscribe(event => {
      if (event.event !== 'machine://ready') return
      const progress: ReadyProgress = event.payload
      queryClient.setQueryData(machineQueryKeys.ready, progress)
      if (progress.report)
        queryClient.setQueryData(machineQueryKeys.report, progress.report)
    })
    return () => subscription.unsubscribe()
  }, [queryClient])
  return useClientQuery(machineQueryKeys.ready, () =>
    client.computerReadyStatus()
  )
}

/** Go ahead: runs the steps the user saw, in the background */
export function useGetComputerReady() {
  const { t } = useTranslation()
  return useClientMutation(
    (steps: ReadyStep[]) => client.getComputerReady(steps),
    {
      invalidates: machineQueryKeys.ready,
      onError: error =>
        toastError(
          error,
          t('machine.ready.startFailed', { error: plainError(error) })
        ),
    }
  )
}

export function useMachineSettings() {
  return useClientQuery(machineQueryKeys.settings, () =>
    client.machineSettings()
  )
}

/** The answer to "Start Docker automatically when Nandi opens?" */
export function useSetStartDockerOnOpen() {
  return useClientMutation(
    (start: boolean) => client.setStartDockerOnOpen(start),
    { invalidates: machineQueryKeys.settings }
  )
}

/**
 * Reset sandbox: removes Nandi's own containers and networks and makes
 * them again (refused while a run is active, which comes back as the error)
 */
export function useResetSandbox() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  return useClientMutation(() => client.resetSandbox(), {
    onSuccess: report => {
      void queryClient.invalidateQueries({ queryKey: machineQueryKeys.report })
      toast.success(
        t('machine.reset.done', {
          containers: report.containersRemoved,
          networks: report.networksRemoved,
        }),
        report.warnings.length > 0
          ? {
              description: t('machine.reset.warning', {
                items: report.warnings.join('; '),
              }),
            }
          : undefined
      )
    },
    onError: error =>
      toastError(
        error,
        t('machine.reset.failed', { error: plainError(error) })
      ),
  })
}

/** The containers Nandi runs on this computer (Settings › This computer) */
export function useContainers() {
  return useClientQuery(
    machineQueryKeys.containers,
    () => client.listContainers(),
    { refetchInterval: 10_000 }
  )
}

/** Stops one container by ID */
export function useStopContainer() {
  const { t } = useTranslation()
  return useClientMutation((id: string) => client.stopContainer(id), {
    invalidates: machineQueryKeys.containers,
    onError: error =>
      toastError(
        error,
        t('machine.containers.failed', { error: plainError(error) })
      ),
  })
}

/** Stops the sandboxes and browsers nobody is using */
export function useStopIdleContainers() {
  const { t } = useTranslation()
  return useClientMutation(() => client.stopIdleContainers(), {
    invalidates: machineQueryKeys.containers,
    onError: error =>
      toastError(
        error,
        t('machine.containers.failed', { error: plainError(error) })
      ),
  })
}
