import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Info } from 'lucide-react'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { client } from '@/lib/client'
import { openSettings } from '@/lib/settings-nav'

/**
 * A calm note when the AWS sign-in expired (`aws://credentials_expired`),
 * pointing to Settings → Cloud credentials. It goes when the profile
 * changes (`aws://profile_changed`), as a new login does.
 */
export function AwsSignInBanner() {
  const { t } = useTranslation()
  const [expired, setExpired] = useState(false)

  useEffect(() => {
    const subscription = client.subscribe(event => {
      if (event.event === 'aws://credentials_expired') setExpired(true)
      else if (event.event === 'aws://profile_changed') setExpired(false)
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
