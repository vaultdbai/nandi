import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import { FolderOpen, Plus } from 'lucide-react'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Spinner } from '@/components/ui/spinner'
import {
  useCreateProfile,
  useOpenProfile,
  useProfiles,
  useRemoveProfile,
  useRenameProfile,
} from '@/hooks/useProfiles'
import type { ProfileInfo } from '@/lib/bindings'
import { SettingsGroup, SettingsSectionFrame } from '../SettingsFrame'

/**
 * Settings › Profiles: a profile is a separate Nandi home with its own
 * agents, chats, sign-ins and keys. Open one in a new window (one window
 * per profile), add one, rename it, or take it off the list (its folder
 * stays). Desktop only.
 */
export function ProfilesSection() {
  const { t } = useTranslation()
  const profiles = useProfiles()

  let body: React.ReactNode
  if (profiles.error) {
    body = (
      <p className="text-sm text-muted-foreground">
        {t('settings.profiles.desktopOnly')}
      </p>
    )
  } else if (profiles.isPending) {
    body = <Spinner />
  } else {
    body = (
      <>
        <ul
          aria-label={t('settings.section.profiles')}
          className="flex flex-col divide-y rounded-lg border"
        >
          {profiles.data.map(profile => (
            <ProfileRow key={profile.path} profile={profile} />
          ))}
        </ul>
        <NewProfile />
      </>
    )
  }

  return (
    <SettingsSectionFrame
      title={t('settings.section.profiles')}
      description={t('settings.profiles.description')}
    >
      {body}
    </SettingsSectionFrame>
  )
}

function ProfileRow({ profile }: { profile: ProfileInfo }) {
  const { t } = useTranslation()
  const open = useOpenProfile()
  const rename = useRenameProfile()
  const remove = useRemoveProfile()
  const [editing, setEditing] = useState(false)
  const [name, setName] = useState(profile.name)
  const [removing, setRemoving] = useState(false)

  const save = () =>
    rename.mutate(
      { path: profile.path, name },
      {
        onSuccess: () => setEditing(false),
        onError: error => toast.error(error.message),
      }
    )

  return (
    <li className="flex flex-wrap items-center gap-3 p-3">
      <div className="min-w-0 flex-1">
        {editing ? (
          <form
            className="flex items-center gap-2"
            onSubmit={event => {
              event.preventDefault()
              save()
            }}
          >
            <Input
              value={name}
              onChange={event => setName(event.target.value)}
              aria-label={t('settings.profiles.name')}
              autoFocus
            />
            <Button type="submit" size="sm" disabled={rename.isPending}>
              {t('settings.profiles.save')}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              onClick={() => {
                setName(profile.name)
                setEditing(false)
              }}
            >
              {t('settings.profiles.cancel')}
            </Button>
          </form>
        ) : (
          <div className="flex items-center gap-2">
            <span className="truncate text-sm font-medium">{profile.name}</span>
            {profile.isCurrent && (
              <Badge variant="secondary">
                {t('settings.profiles.thisWindow')}
              </Badge>
            )}
          </div>
        )}
        <p className="truncate text-xs text-muted-foreground" dir="ltr">
          {profile.path}
        </p>
      </div>
      {!editing && (
        <div className="flex shrink-0 items-center gap-1">
          <Button
            size="sm"
            variant="outline"
            disabled={profile.isCurrent || open.isPending}
            onClick={() =>
              open.mutate(profile.path, {
                onError: error => toast.error(error.message),
              })
            }
          >
            {t('settings.profiles.open')}
          </Button>
          {!profile.isDefault && (
            <>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => {
                  setName(profile.name)
                  setEditing(true)
                }}
              >
                {t('settings.profiles.rename')}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => setRemoving(true)}
              >
                {t('settings.profiles.remove')}
              </Button>
            </>
          )}
        </div>
      )}
      <AlertDialog open={removing} onOpenChange={setRemoving}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t('settings.profiles.removeTitle', { name: profile.name })}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {t('settings.profiles.removeBody')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>
              {t('settings.profiles.cancel')}
            </AlertDialogCancel>
            <AlertDialogAction
              onClick={() =>
                remove.mutate(profile.path, {
                  onError: error => toast.error(error.message),
                })
              }
            >
              {t('settings.profiles.remove')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </li>
  )
}

/** A name and a folder (pick an empty one, or make a new one in the picker) */
function NewProfile() {
  const { t } = useTranslation()
  const create = useCreateProfile()
  const [name, setName] = useState('')
  const [path, setPath] = useState('')

  const browse = async () => {
    const { open } = await import('@tauri-apps/plugin-dialog')
    const chosen = await open({ directory: true, multiple: false })
    if (typeof chosen === 'string') setPath(chosen)
  }

  return (
    <SettingsGroup
      title={t('settings.profiles.new')}
      description={t('settings.profiles.newDescription')}
    >
      <form
        className="flex flex-col gap-3"
        onSubmit={event => {
          event.preventDefault()
          create.mutate(
            { name, path },
            {
              onSuccess: profile => {
                setName('')
                setPath('')
                toast.success(
                  t('settings.profiles.created', { name: profile.name })
                )
              },
              onError: error => toast.error(error.message),
            }
          )
        }}
      >
        <div className="flex flex-col gap-1">
          <Label htmlFor="profile-name">{t('settings.profiles.name')}</Label>
          <Input
            id="profile-name"
            value={name}
            onChange={event => setName(event.target.value)}
          />
        </div>
        <div className="flex flex-col gap-1">
          <Label htmlFor="profile-folder">
            {t('settings.profiles.folder')}
          </Label>
          <div className="flex gap-2">
            <Input
              id="profile-folder"
              value={path}
              dir="ltr"
              onChange={event => setPath(event.target.value)}
            />
            <Button
              type="button"
              variant="outline"
              onClick={() => void browse()}
            >
              <FolderOpen />
              {t('settings.profiles.browse')}
            </Button>
          </div>
        </div>
        <div>
          <Button
            type="submit"
            disabled={!name.trim() || !path.trim() || create.isPending}
          >
            <Plus />
            {t('settings.profiles.create')}
          </Button>
        </div>
      </form>
    </SettingsGroup>
  )
}
