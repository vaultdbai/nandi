/**
 * Profiles: named Nandi homes on this computer (TanStack Query). Desktop
 * only; the browser's answer is an error the section shows calmly.
 */
import { client } from '@/lib/client'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'

export const profileQueryKeys = {
  all: ['profiles'] as const,
}

export function useProfiles() {
  return useClientQuery(profileQueryKeys.all, () => client.listProfiles(), {
    retry: false,
  })
}

const refresh = { invalidates: profileQueryKeys.all }

export function useCreateProfile() {
  return useClientMutation(
    ({ name, path }: { name: string; path: string }) =>
      client.createProfile(name, path),
    refresh
  )
}

export function useRenameProfile() {
  return useClientMutation(
    ({ path, name }: { path: string; name: string }) =>
      client.renameProfile(path, name),
    refresh
  )
}

/** Takes the profile off the list; its folder stays */
export function useRemoveProfile() {
  return useClientMutation(
    (path: string) => client.removeProfile(path),
    refresh
  )
}

/** Starts another Nandi on the profile, in a new window. That Nandi marks it as the last used. */
export function useOpenProfile() {
  return useClientMutation((path: string) => client.openProfile(path), refresh)
}
