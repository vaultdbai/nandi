import { useTranslation } from 'react-i18next'
import { TriangleAlert } from 'lucide-react'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import { Switch } from '@/components/ui/switch'
import { useAwsProfiles } from '@/hooks/useAwsAuth'
import { AwsProfileField } from './AwsProfileField'
import { AwsSignInBanner } from './AwsSignInBanner'
import {
  MAX_SESSION_MINUTES,
  MIN_SESSION_MINUTES,
  givesTemporaryKeys,
  minutesError,
  parseRegions,
  roleError,
  type AwsAccessMode,
} from './aws-settings-model'

/** The part of the editor's draft this section edits */
export interface AwsSettings {
  awsProfile: string
  awsMode: AwsAccessMode
  awsRole: string
  awsSessionMinutes: string
  awsRegions: string
  awsAllowChanges: boolean
}

/**
 * How an agent reaches AWS: the mode, the profile, a role for temporary
 * sign-ins, session minutes and regions. Short-lived keys let AWS enforce
 * the agent's grants, with no per-call approval; they are read-only unless
 * "Allow changes" is on.
 */
export function AwsSettingsFields({
  value,
  onChange,
}: {
  value: AwsSettings
  onChange: (patch: Partial<AwsSettings>) => void
}) {
  const { t } = useTranslation()
  const profiles = useAwsProfiles()
  const keys = value.awsMode === 'keys'
  const signIn = (profiles.data ?? []).find(profile =>
    value.awsProfile ? profile.name === value.awsProfile : profile.isDefault
  )
  // Both modes: the backend asks for a role whenever the sign-in is temporary
  const needsRole =
    value.awsRole.trim() === '' &&
    signIn !== undefined &&
    givesTemporaryKeys(signIn.kind)
  const role = roleError(value.awsRole)
  const minutes = keys ? minutesError(value.awsSessionMinutes) : null
  const regions = parseRegions(value.awsRegions).error
  const range = { min: MIN_SESSION_MINUTES, max: MAX_SESSION_MINUTES }

  return (
    <div className="flex flex-col gap-4">
      <AwsSignInBanner profile={value.awsProfile} />

      <div className="space-y-1.5">
        <Label id="agent-aws-mode-label">
          {t('agentPage.settings.awsModeLabel')}
        </Label>
        <RadioGroup
          aria-labelledby="agent-aws-mode-label"
          value={value.awsMode}
          onValueChange={mode =>
            onChange({ awsMode: mode === 'keys' ? 'keys' : 'proxy' })
          }
          className="gap-3"
        >
          <ModeOption
            mode="proxy"
            label={t('agentPage.settings.awsModeProxy')}
            hint={t('agentPage.settings.awsModeProxyHint')}
          />
          <ModeOption
            mode="keys"
            label={t('agentPage.settings.awsModeKeys')}
            hint={t('agentPage.settings.awsModeKeysHint')}
          />
        </RadioGroup>
      </div>

      <AwsProfileField
        value={value.awsProfile}
        onChange={awsProfile => onChange({ awsProfile })}
      />

      <div className="space-y-1.5">
        <Label htmlFor="agent-aws-role">
          {t('agentPage.settings.awsRole')}
        </Label>
        <Input
          id="agent-aws-role"
          dir="ltr"
          value={value.awsRole}
          placeholder="arn:aws:iam::123456789012:role/…"
          onChange={event => onChange({ awsRole: event.target.value })}
        />
        {role ? (
          <p role="alert" className="text-xs text-destructive">
            {t('editor.errors.awsRole')}
          </p>
        ) : (
          <p className="text-xs text-muted-foreground">
            {t('agentPage.settings.awsRoleHint')}
          </p>
        )}
        {needsRole && (
          <p
            role="status"
            className="text-xs text-amber-600 dark:text-amber-400"
          >
            {t('agentPage.settings.awsNeedsRole')}
          </p>
        )}
      </div>

      {keys && (
        <div className="space-y-1.5">
          <Label htmlFor="agent-aws-minutes">
            {t('agentPage.settings.awsMinutes')}
          </Label>
          <Input
            id="agent-aws-minutes"
            dir="ltr"
            inputMode="numeric"
            value={value.awsSessionMinutes}
            placeholder={String(MAX_SESSION_MINUTES)}
            onChange={event =>
              onChange({ awsSessionMinutes: event.target.value })
            }
          />
          {minutes ? (
            <p role="alert" className="text-xs text-destructive">
              {t('editor.errors.awsMinutes', range)}
            </p>
          ) : (
            <p className="text-xs text-muted-foreground">
              {t('agentPage.settings.awsMinutesHint', range)}
            </p>
          )}
        </div>
      )}

      <div className="space-y-1.5">
        <Label htmlFor="agent-aws-regions">
          {t('agentPage.settings.awsRegions')}
        </Label>
        <Input
          id="agent-aws-regions"
          dir="ltr"
          value={value.awsRegions}
          placeholder="us-east-1, eu-west-1"
          onChange={event => onChange({ awsRegions: event.target.value })}
        />
        {regions ? (
          <p role="alert" className="text-xs text-destructive">
            {t('editor.errors.awsRegions')}
          </p>
        ) : (
          <p className="text-xs text-muted-foreground">
            {t('agentPage.settings.awsRegionsHint')}
          </p>
        )}
      </div>

      {keys && (
        <div className="space-y-2">
          <div className="flex items-center justify-between gap-2">
            <Label htmlFor="agent-aws-allow-changes">
              {t('agentPage.settings.awsAllowChanges')}
            </Label>
            <Switch
              id="agent-aws-allow-changes"
              checked={value.awsAllowChanges}
              onCheckedChange={awsAllowChanges =>
                onChange({ awsAllowChanges })
              }
            />
          </div>
          <p className="text-xs text-muted-foreground">
            {t('agentPage.settings.awsAllowChangesHint')}
          </p>
          {value.awsAllowChanges && (
            <Alert variant="destructive">
              <TriangleAlert />
              <AlertDescription>
                {t('agentPage.settings.awsAllowChangesWarning')}
              </AlertDescription>
            </Alert>
          )}
        </div>
      )}
    </div>
  )
}

function ModeOption({
  mode,
  label,
  hint,
}: {
  mode: AwsAccessMode
  label: string
  hint: string
}) {
  const id = `agent-aws-mode-${mode}`
  return (
    <div className="flex items-start gap-2">
      <RadioGroupItem id={id} value={mode} className="mt-0.5" />
      <div className="space-y-0.5">
        <Label htmlFor={id}>{label}</Label>
        <p className="text-xs text-muted-foreground">{hint}</p>
      </div>
    </div>
  )
}
