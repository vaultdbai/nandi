import { useTranslation } from 'react-i18next'
import { Alert, AlertDescription } from '@/components/ui/alert'

/**
 * "Managed by your organization": shown where a setting the managed policy
 * turns off would otherwise be edited, then refused on save
 */
export function ManagedByOrgNotice({ what }: { what: string }) {
  const { t } = useTranslation()
  return (
    <Alert>
      <AlertDescription>
        <span className="font-medium">{t('managedPolicy.title')}</span>{' '}
        {what}
      </AlertDescription>
    </Alert>
  )
}
