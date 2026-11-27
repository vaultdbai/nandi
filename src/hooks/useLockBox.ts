/**
 * Settings › Lock box: the box's own lock, the keys by name and rules, the
 * passwords by site, and the calls that change them. A key's value goes in
 * once, with `useAddKey`, a password with a CSV import, and neither comes
 * back.
 */
import { client } from '@/lib/client'
import type { KeyRules, NewKey } from '@/lib/bindings'
import { useClientMutation, useClientQuery } from '@/hooks/useClientQuery'

export const lockBoxQueryKeys = {
  all: ['lock-box'] as const,
}

/** Refetched every half minute: last use and unlocks change as agents work */
export function useLockBox() {
  return useClientQuery(lockBoxQueryKeys.all, () => client.getLockBox(), {
    refetchInterval: 30_000,
  })
}

export function useAddKey() {
  return useClientMutation((key: NewKey) => client.addLockBoxKey(key), {
    invalidates: lockBoxQueryKeys.all,
  })
}

export function useUpdateKey() {
  return useClientMutation(
    (input: { name: string; rules: KeyRules }) =>
      client.updateLockBoxKey(input.name, input.rules),
    { invalidates: lockBoxQueryKeys.all }
  )
}

export function useDeleteKey() {
  return useClientMutation((name: string) => client.deleteLockBoxKey(name), {
    invalidates: lockBoxQueryKeys.all,
  })
}

export function useUnlockKey() {
  return useClientMutation((name: string) => client.unlockLockBoxKey(name), {
    invalidates: lockBoxQueryKeys.all,
  })
}

export function useLockKey() {
  return useClientMutation((name: string) => client.lockLockBoxKey(name), {
    invalidates: lockBoxQueryKeys.all,
  })
}

// --- The box's own lock ------------------------------------------------------

/** Step 1: the password; answers with the recovery phrase, shown once */
export function useStartSetup() {
  return useClientMutation((password: string) =>
    client.startLockBoxSetup(password)
  )
}

/** Step 2: three of the phrase's words back; seals the keys, unlocks */
export function useFinishSetup() {
  return useClientMutation(
    (words: string[]) => client.finishLockBoxSetup(words),
    { invalidates: lockBoxQueryKeys.all }
  )
}

export function useUnlockBox() {
  return useClientMutation(
    (password: string) => client.unlockLockBox(password),
    { invalidates: lockBoxQueryKeys.all }
  )
}

export function useLockBoxNow() {
  return useClientMutation(() => client.lockLockBox(), {
    invalidates: lockBoxQueryKeys.all,
  })
}

/** A forgotten password: the recovery phrase sets a new one */
export function useRecoverBox() {
  return useClientMutation(
    (input: { phrase: string; password: string }) =>
      client.recoverLockBox(input.phrase, input.password),
    { invalidates: lockBoxQueryKeys.all }
  )
}

/** Deletes every key and password, and the box's password */
export function useResetBox() {
  return useClientMutation((confirm: string) => client.resetLockBox(confirm), {
    invalidates: lockBoxQueryKeys.all,
  })
}

export function useSetUnlockMinutes() {
  return useClientMutation(
    (minutes: number) => client.setLockBoxUnlockMinutes(minutes),
    { invalidates: lockBoxQueryKeys.all }
  )
}

// --- Passwords ---------------------------------------------------------------

/** What a CSV holds: sites and usernames, never a password */
export function usePreviewImport() {
  return useClientMutation((path: string) => client.previewPasswordImport(path))
}

export function useImportPasswords() {
  return useClientMutation(
    (input: { path: string; updateSaved: boolean }) =>
      client.importPasswords(input.path, input.updateSaved),
    { invalidates: lockBoxQueryKeys.all }
  )
}

/** Deletes the CSV imported last: it holds every password in plain text */
export function useDeleteImportedFile() {
  return useClientMutation(() => client.deleteImportedPasswordFile())
}

/** "Always allow <agent> to sign in to <site>" (the sign-in card's button) */
export function useAllowSignIn() {
  return useClientMutation(
    (input: { agentId: string; site: string }) =>
      client.allowLockBoxSignIn(input.agentId, input.site),
    { invalidates: lockBoxQueryKeys.all }
  )
}

/** Removes an "Always allow": the next fill asks again */
export function useRemoveSignIn() {
  return useClientMutation(
    (input: { agentId: string; site: string }) =>
      client.removeLockBoxSignIn(input.agentId, input.site),
    { invalidates: lockBoxQueryKeys.all }
  )
}

export function useDeletePassword() {
  return useClientMutation((id: string) => client.deleteLockBoxPassword(id), {
    invalidates: lockBoxQueryKeys.all,
  })
}
