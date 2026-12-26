import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Info } from 'lucide-react'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { useAwsCredentials } from '@/hooks/useAwsAuth'
import { client } from '@/lib/client'
import { openSettings } from '@/lib/settings-nav'

/**
 * A calm note when the AWS sign-in expired (`aws://credentials_expired`),
 * pointing to Settings → Cloud credentials. The event fires once, so the
 * banner also reads the sign-in's state when it mounts. A new login
 * (`aws://profile_changed`) clears the event's part.
 */
export function AwsSignInBanner({ profile }: { profile: string }) {
  const { t } = useTranslation()
  const [announced, setAnnounced] = useState(false)
  const status = useAwsCredentials(profile || null)
  const expired = announced || status.data?.expired === true

  useEffect(() => {
    const subscription = client.subscribe(event => {
      if (event.event === 'aws://credentials_expired') setAnnounced(true)
      else if (event.event === 'aws://profile_changed') setAnnounced(false)
    })
    return subscription.unsubscribe
  }, [])

  if (!expired) return null
  return (
    <Alert data-testid="aws-signin-expired">
      <Info />
      <AlertDescription className="flex flex-wrap items-center gap-2">
        {t('agentPage.settings.awsExpired')}
        <Button
          type="button"
          size="sm"
          variant="outline"
          onClick={() => openSettings('cloud')}
        >
          {t('agentPage.settings.awsExpiredAction')}
        </Button>
      </AlertDescription>
    </Alert>
  )
}
