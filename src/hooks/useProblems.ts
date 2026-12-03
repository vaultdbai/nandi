/**
 * What went wrong on this computer (a download, a network, Docker): the
 * core's in-memory record of problems, kept live by `problems://changed`,
 * which carries the whole list. Home shows it; Nandi reads the same record.
 */
import { useEffect } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { client } from '@/lib/client'
import type { Problem } from '@/lib/bindings'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'
import { plainError, toastError } from '@/lib/toast-error'

export const problemQueryKeys = {
  all: ['problems'] as const,
}

export function useProblems() {
  const queryClient = useQueryClient()
  useEffect(() => {
    const subscription = client.subscribe(event => {
      if (event.event !== 'problems://changed') return
      queryClient.setQueryData<Problem[]>(
        problemQueryKeys.all,
        event.payload.problems
      )
    })
    return () => subscription.unsubscribe()
  }, [queryClient])
  return useClientQuery(problemQueryKeys.all, () => client.listProblems(), {
    retry: false,
  })
}

/** The user doesn't want to see it; it comes back if the step fails again */
export function useDismissProblem() {
  return useClientMutation((id: string) => client.dismissProblem(id), {
    invalidates: problemQueryKeys.all,
  })
}

/** Runs the failed step again; the step reports how it went */
export function useRetryProblem() {
  const { t } = useTranslation()
  return useClientMutation((id: string) => client.retryProblem(id), {
    invalidates: problemQueryKeys.all,
    onError: error =>
      toastError(
        error,
        t('home.problems.retryFailed', { error: plainError(error) })
      ),
  })
}
