import { useTranslation } from 'react-i18next'
import { useNavigationStore } from '@/store/navigation-store'

/** The Request a `work_start` call opened, with the link to its page */
export function RequestCard({ requestId }: { requestId: string }) {
  const { t } = useTranslation()
  const navigate = useNavigationStore(state => state.navigate)
  return (
    <div
      data-testid="request-card"
      className="ms-12 mt-1.5 flex items-center gap-2 rounded-lg border bg-muted/30 px-3 py-2 text-xs"
    >
      <span className="font-medium">{t('chat.receipt.request')}</span>
      <button
        type="button"
        className="ms-auto text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
        onClick={() => navigate({ kind: 'request', requestId })}
      >
        {t('chat.receipt.openRequest')}
      </button>
    </div>
  )
}
