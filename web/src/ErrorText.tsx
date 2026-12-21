import { CircleAlertIcon } from 'lucide-react'
import { ApiError } from './api'
import { Alert, AlertDescription, AlertTitle } from './components/ui/alert'
import { t } from './i18n'

export const textOfError = (error: unknown) => (error instanceof ApiError && t.errors[error.code]) || t.errors.internal!

export function ErrorText({ error }: { error: unknown }) {
  if (!error) return null
  const detail = error instanceof ApiError && (error.detail || (error.wait && error.wait > 1 && t.tryAgainIn(error.wait)))
  return (
    <Alert variant="destructive">
      <CircleAlertIcon />
      <AlertTitle>{textOfError(error)}</AlertTitle>
      {detail && <AlertDescription dir="auto" className="wrap-anywhere">{detail}</AlertDescription>}
    </Alert>
  )
}
