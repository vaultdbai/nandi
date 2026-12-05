import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Plus, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Spinner } from '@/components/ui/spinner'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { useAddMcpServer, useCheckMcpServer } from '@/hooks/useConnectorHub'
import type { McpServerCheck, McpServerInput } from '@/lib/bindings'
import {
  canAdd,
  formFrom,
  formProblem,
  serverInput,
  suggestedChoices,
  type SecretRow,
  type ServerForm,
  type ToolChoices,
} from './add-server-model'

/**
 * Library › Connectors › Add MCP server, and the review of a server found
 * in Claude Code (`review`, pre-filled with names only). Check starts the
 * server once and lists its tools; the person confirms which only read;
 * Add saves it with no grants, so an agent's first call asks.
 */
export function AddMcpServerDialog({
  open,
  review,
  onOpenChange,
}: {
  open: boolean
  /** A found server to review; `null` for a new one */
  review: McpServerInput | null
  onOpenChange: (open: boolean) => void
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        {open && (
          <AddServerBody
            // A new review starts a fresh form
            key={review?.importKey ?? review?.id ?? 'new'}
            review={review}
            onDone={() => onOpenChange(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function AddServerBody({
  review,
  onDone,
}: {
  review: McpServerInput | null
  onDone: () => void
}) {
  const { t } = useTranslation()
  const [form, setForm] = useState<ServerForm>(() => formFrom(review))
  const [check, setCheck] = useState<McpServerCheck | null>(null)
  const [choices, setChoices] = useState<ToolChoices>({})
  const checking = useCheckMcpServer()
  const adding = useAddMcpServer()
  const problem = formProblem(form)

  const set = <K extends keyof ServerForm>(key: K, value: ServerForm[K]) => {
    setForm(current => ({ ...current, [key]: value }))
    // What runs changed: check again
    setCheck(null)
  }

  const runCheck = () => {
    checking.mutate(serverInput(form, null, {}), {
      onSuccess: result => {
        setCheck(result)
        setChoices(suggestedChoices(result.tools))
      },
      onError: error =>
        toast.error(t('addServer.checkFailed'), { description: String(error) }),
    })
  }

  const add = () => {
    adding.mutate(serverInput(form, check, choices), {
      onSuccess: connector => {
        toast.success(t('addServer.added', { name: connector.name }), {
          description: t('addServer.addedBody'),
        })
        onDone()
      },
      onError: error =>
        toast.error(t('addServer.addFailed'), { description: String(error) }),
    })
  }

  const secretRows = form.server === 'url' ? 'headers' : 'env'

  return (
    <>
      <DialogHeader>
        <DialogTitle>
          {review ? t('addServer.reviewTitle') : t('addServer.title')}
        </DialogTitle>
        <DialogDescription>
          {review
            ? t('addServer.reviewDescription')
            : t('addServer.description')}
        </DialogDescription>
      </DialogHeader>
      <div className="space-y-4">
        <Field
          label={t('addServer.name')}
          value={form.name}
          onChange={value => set('name', value)}
        />
        <Tabs
          value={form.server}
          onValueChange={value =>
            set('server', value === 'command' ? 'command' : 'url')
          }
        >
          <TabsList aria-label={t('addServer.how')}>
            <TabsTrigger value="url">{t('addServer.byUrl')}</TabsTrigger>
            <TabsTrigger value="command">
              {t('addServer.byCommand')}
            </TabsTrigger>
          </TabsList>
        </Tabs>
        {form.server === 'url' ? (
          <>
            <Field
              label={t('addServer.url')}
              placeholder="https://mcp.example.com/mcp"
              value={form.url}
              onChange={value => set('url', value)}
              ltr
            />
            <label className="flex items-center gap-2 text-sm">
              <Checkbox
                checked={form.oauth}
                onCheckedChange={value => set('oauth', value === true)}
              />
              {t('addServer.oauth')}
            </label>
          </>
        ) : (
          <Field
            label={t('addServer.command')}
            hint={t('addServer.commandHint')}
            placeholder="npx -y @scope/server@1.2.3"
            value={form.command}
            onChange={value => set('command', value)}
            ltr
          />
        )}
        <AreaField
          label={t('addServer.hosts')}
          hint={t('addServer.hostsHint')}
          value={form.hosts}
          onChange={value => set('hosts', value)}
        />
        <SecretRows
          title={
            secretRows === 'env' ? t('addServer.env') : t('addServer.headers')
          }
          rows={form[secretRows]}
          onChange={rows => set(secretRows, rows)}
        />

        {check && <CheckResult check={check} />}
        {check && check.tools.length > 0 && (
          <fieldset className="space-y-2">
            <legend className="text-sm font-medium">
              {t('addServer.tools', { count: check.tools.length })}
            </legend>
            <p className="text-xs text-muted-foreground">
              {t('addServer.toolsHint')}
            </p>
            <ul className="max-h-64 space-y-1 overflow-y-auto rounded-md border p-2">
              {check.tools.map(tool => (
                <li key={tool.name} className="flex items-start gap-2 text-sm">
                  <Checkbox
                    aria-label={t('addServer.onlyReads', { tool: tool.name })}
                    checked={choices[tool.name] ?? false}
                    onCheckedChange={value =>
                      setChoices(current => ({
                        ...current,
                        [tool.name]: value === true,
                      }))
                    }
                    className="mt-0.5"
                  />
                  <div className="min-w-0">
                    <p className="font-mono text-xs" dir="ltr">
                      {tool.name}
                    </p>
                    <p className="text-xs text-muted-foreground">
                      {tool.description}
                      {tool.readOnlyHint && ` · ${t('addServer.hinted')}`}
                    </p>
                  </div>
                </li>
              ))}
            </ul>
          </fieldset>
        )}
      </div>
      <DialogFooter>
        {problem && (
          <p className="me-auto text-xs text-muted-foreground">{t(problem)}</p>
        )}
        <Button variant="outline" onClick={onDone}>
          {t('addServer.cancel')}
        </Button>
        <Button
          variant={check ? 'outline' : 'default'}
          disabled={problem !== null || checking.isPending}
          onClick={runCheck}
        >
          {checking.isPending && <Spinner />}
          {check ? t('addServer.checkAgain') : t('addServer.check')}
        </Button>
        {check && (
          <Button disabled={!canAdd(check) || adding.isPending} onClick={add}>
            {adding.isPending && <Spinner />}
            {t('addServer.add')}
          </Button>
        )}
      </DialogFooter>
    </>
  )
}

function CheckResult({ check }: { check: McpServerCheck }) {
  const { t } = useTranslation()
  if (check.needsThisComputer) {
    return (
      <Alert variant="destructive">
        <AlertTitle>{t('addServer.needsThisComputer')}</AlertTitle>
        <AlertDescription>{check.needsThisComputer}</AlertDescription>
      </Alert>
    )
  }
  return (
    <div className="space-y-2">
      <p className="text-sm">
        {t('addServer.runs')}{' '}
        <code className="break-all text-xs" dir="ltr">
          {check.runs}
        </code>
      </p>
      {check.pinnedFrom && (
        <p className="text-xs text-muted-foreground">
          {t('addServer.pinned', { from: check.pinnedFrom })}
        </p>
      )}
      {check.needsSignIn && (
        <Alert>
          <AlertTitle>{t('addServer.needsSignIn')}</AlertTitle>
          <AlertDescription>{t('addServer.needsSignInBody')}</AlertDescription>
        </Alert>
      )}
      {check.error && (
        <Alert variant="destructive">
          <AlertTitle>{t('addServer.didntStart')}</AlertTitle>
          <AlertDescription>
            <span className="break-words">{check.error}</span>{' '}
            {t('addServer.didntStartBody')}
          </AlertDescription>
        </Alert>
      )}
      {!check.error && !check.needsSignIn && check.tools.length === 0 && (
        <p className="text-xs text-muted-foreground">
          {t('addServer.noTools')}
        </p>
      )}
    </div>
  )
}

function SecretRows({
  title,
  rows,
  onChange,
}: {
  title: string
  rows: SecretRow[]
  onChange: (rows: SecretRow[]) => void
}) {
  const { t } = useTranslation()
  const setRow = (index: number, row: SecretRow) =>
    onChange(rows.map((current, i) => (i === index ? row : current)))
  return (
    <fieldset className="space-y-2">
      <legend className="text-sm font-medium">{title}</legend>
      <p className="text-xs text-muted-foreground">{t('addServer.keychain')}</p>
      {rows.map((row, index) => (
        <div
          // Rows have no id until named; the row's place is its key
          key={index}
          className="flex flex-wrap items-center gap-2"
        >
          <Input
            aria-label={t('addServer.secretName')}
            placeholder={t('addServer.secretName')}
            dir="ltr"
            className="w-48"
            value={row.name}
            onChange={event =>
              setRow(index, { ...row, name: event.target.value })
            }
          />
          <Input
            type="password"
            aria-label={t('addServer.secretValue')}
            placeholder={
              row.imported
                ? t('addServer.fromClaudeCode')
                : t('addServer.secretValue')
            }
            className="min-w-40 flex-1"
            autoComplete="off"
            value={row.value}
            onChange={event =>
              setRow(index, { ...row, value: event.target.value })
            }
          />
          <Button
            size="icon"
            variant="ghost"
            aria-label={t('addServer.removeRow')}
            onClick={() => onChange(rows.filter((_, i) => i !== index))}
          >
            <Trash2 />
          </Button>
        </div>
      ))}
      <Button
        size="sm"
        variant="outline"
        onClick={() =>
          onChange([...rows, { name: '', value: '', imported: false }])
        }
      >
        <Plus />
        {t('addServer.addRow')}
      </Button>
    </fieldset>
  )
}

function Field({
  label,
  hint,
  placeholder,
  value,
  onChange,
  ltr,
}: {
  label: string
  hint?: string
  placeholder?: string
  value: string
  onChange: (value: string) => void
  ltr?: boolean
}) {
  const id = useId()
  return (
    <div className="space-y-1">
      <Label htmlFor={id}>{label}</Label>
      <Input
        id={id}
        dir={ltr ? 'ltr' : undefined}
        placeholder={placeholder}
        value={value}
        onChange={event => onChange(event.target.value)}
      />
      {hint && <p className="text-xs text-muted-foreground">{hint}</p>}
    </div>
  )
}

function AreaField({
  label,
  hint,
  value,
  onChange,
}: {
  label: string
  hint: string
  value: string
  onChange: (value: string) => void
}) {
  const id = useId()
  return (
    <div className="space-y-1">
      <Label htmlFor={id}>{label}</Label>
      <Textarea
        id={id}
        dir="ltr"
        rows={2}
        value={value}
        onChange={event => onChange(event.target.value)}
      />
      <p className="text-xs text-muted-foreground">{hint}</p>
    </div>
  )
}
