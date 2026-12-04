import { useState } from 'react'
import { useTranslation } from 'react-i18next'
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
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { NativeSelect, NativeSelectOption } from '@/components/ui/native-select'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import { useLocalImages } from '@/hooks/useImages'
import {
  IMAGE_CHOICES,
  choiceFromFields,
  fieldsFromChoice,
  imageSize,
  referenceError,
  registryOf,
  type ImageChoiceKind,
  type ImageFields,
} from './agent-image-model'

/**
 * "Which image does this agent run in?": Nandi's default, an image already
 * on this computer, or the person's own image by reference (downloaded
 * with their Docker sign-in after a confirm). Any image without Nandi's
 * sandbox gets Nandi's layer on top when the agent first runs.
 */
export function AgentImageChooser({
  idPrefix,
  value,
  onChange,
  disabled = false,
}: {
  idPrefix: string
  value: ImageFields
  onChange: (fields: ImageFields) => void
  disabled?: boolean
}) {
  const { t } = useTranslation()
  const localQuery = useLocalImages()
  const local = localQuery.data ?? []
  const saved = choiceFromFields(value, local)
  const [kind, setKind] = useState<ImageChoiceKind>(saved.kind)
  const [typed, setTyped] = useState(
    saved.kind === 'own' ? saved.reference : ''
  )
  const [confirming, setConfirming] = useState(false)
  const typedError = typed.trim() ? referenceError(typed) : null

  const choose = (next: ImageChoiceKind) => {
    setKind(next)
    if (next === 'default')
      onChange(fieldsFromChoice({ kind: next, reference: '' }, local))
  }

  const pickLocal = (reference: string) =>
    onChange(fieldsFromChoice({ kind: 'local', reference }, local))

  const useTyped = () =>
    onChange(fieldsFromChoice({ kind: 'own', reference: typed }, local))

  return (
    <fieldset disabled={disabled} className="space-y-2">
      <legend className="sr-only">{t('agentPage.image.title')}</legend>
      <p className="text-xs text-muted-foreground">
        {t('agentPage.image.intro')}
      </p>
      <RadioGroup
        value={kind}
        onValueChange={next => choose(next as ImageChoiceKind)}
        className="grid gap-2"
      >
        {IMAGE_CHOICES.map(option => (
          <label
            key={option}
            htmlFor={`${idPrefix}-image-${option}`}
            className="flex cursor-pointer items-start gap-2 rounded-md border p-2 text-sm"
          >
            <RadioGroupItem
              id={`${idPrefix}-image-${option}`}
              value={option}
              className="mt-0.5"
            />
            <span className="space-y-0.5">
              <span className="block font-medium">
                {t(`agentPage.image.choices.${option}.name`)}
              </span>
              <span className="block text-xs text-muted-foreground">
                {t(`agentPage.image.choices.${option}.hint`)}
              </span>
            </span>
          </label>
        ))}
      </RadioGroup>

      {kind === 'local' && (
        <div className="space-y-1">
          {localQuery.isError ? (
            <p className="text-xs text-muted-foreground">
              {t('agentPage.image.noDocker')}
            </p>
          ) : local.length === 0 && !localQuery.isLoading ? (
            <p className="text-xs text-muted-foreground">
              {t('agentPage.image.noneLocal')}
            </p>
          ) : (
            <NativeSelect
              id={`${idPrefix}-image-local`}
              aria-label={t('agentPage.image.choices.local.name')}
              dir="ltr"
              value={saved.kind === 'local' ? saved.reference : ''}
              onChange={event => pickLocal(event.target.value)}
            >
              <NativeSelectOption value="" disabled>
                {t('agentPage.image.pickLocal')}
              </NativeSelectOption>
              {local.map(image => (
                <NativeSelectOption
                  key={image.reference}
                  value={image.reference}
                >
                  {image.reference} ({imageSize(image.sizeBytes)}
                  {image.nandiReady ? `, ${t('agentPage.image.ready')}` : ''})
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </div>
      )}

      {kind === 'own' && (
        <div className="space-y-1">
          <div className="flex gap-2">
            <Input
              id={`${idPrefix}-image-own`}
              aria-label={t('agentPage.image.choices.own.name')}
              dir="ltr"
              value={typed}
              placeholder="registry.example.com/team/python-ml:3.11"
              onChange={event => setTyped(event.target.value)}
            />
            <Button
              type="button"
              variant="outline"
              disabled={!typed.trim() || typedError !== null}
              onClick={() => setConfirming(true)}
            >
              {t('agentPage.image.use')}
            </Button>
          </div>
          {typedError && (
            <p role="alert" className="text-xs text-destructive">
              {t(typedError)}
            </p>
          )}
          {saved.kind === 'own' && (
            <p className="text-xs text-muted-foreground" dir="auto">
              {t('agentPage.image.chosen', { reference: saved.reference })}
            </p>
          )}
        </div>
      )}

      <AlertDialog open={confirming} onOpenChange={setConfirming}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t('agentPage.image.confirmTitle')}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {t('agentPage.image.confirmBody', {
                reference: typed.trim(),
                registry: registryOf(typed),
              })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('agentPage.image.cancel')}</AlertDialogCancel>
            <AlertDialogAction onClick={useTyped}>
              {t('agentPage.image.confirmUse')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </fieldset>
  )
}
