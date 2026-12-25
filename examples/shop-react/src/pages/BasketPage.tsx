import { useId, useState, type FormEvent } from 'react'
import { Link } from 'react-router'
import { useApplyCode, useBasket, useRemoveCode, useSetQuantity } from '../api/basket'
import { ApiError, type Refusal } from '../api/client'
import type { Basket, QuoteLine } from '../api/types'
import { Button } from '../components/Button'
import { Loading, SomethingWentWrong } from '../components/Notice'
import { PageTitle, Panel } from '../components/Page'
import { FieldError, TextField } from '../components/TextField'
import { Totals } from '../components/Totals'
import { formatMoney } from '../lib/format'

export function Component() {
  const { basket, isError, refetch } = useBasket()
  return (
    <>
      <PageTitle>Basket</PageTitle>
      {basket === undefined ? (
        isError ? (
          <SomethingWentWrong onRetry={refetch} />
        ) : (
          <Loading />
        )
      ) : basket === null || basket.quote.lines.length === 0 ? (
        <EmptyBasket />
      ) : (
        <FullBasket basket={basket} />
      )}
    </>
  )
}

export function EmptyBasket() {
  return (
    <>
      <p className="mb-4">Your basket is empty.</p>
      <Link to="/" className="font-semibold text-pine-700 underline">
        Find something to brew
      </Link>
    </>
  )
}

function FullBasket({ basket }: { basket: Basket }) {
  return (
    <div className="grid items-start gap-10 lg:grid-cols-[1fr_22rem]">
      <div className="divide-y divide-pine-100">
        {basket.quote.lines.map((line) => (
          <Line key={line.sku} line={line} />
        ))}
      </div>
      <Panel>
        <Totals quote={basket.quote} caption="Order summary" />
        <div className="my-6 border-y border-pine-900/20 py-6">
          {basket.code === null ? <CodeForm /> : <AppliedCode code={basket.code} refused={basket.code_refused} />}
        </div>
        <Link
          to="/checkout"
          className="block rounded-lg bg-pine-900 px-5 py-2.5 text-center font-semibold text-white hover:bg-pine-700"
        >
          Check out
        </Link>
      </Panel>
    </div>
  )
}

function Line({ line }: { line: QuoteLine }) {
  const nameId = useId()
  const setQuantity = useSetQuantity()
  const change = (quantity: number) => setQuantity.mutate({ sku: line.sku, quantity })
  return (
    <div role="group" aria-labelledby={nameId} className="flex flex-wrap items-center gap-x-6 gap-y-3 py-5">
      <div className="flex-1 basis-52">
        <h2 id={nameId} className="font-semibold">
          {line.name}
        </h2>
        <p className="text-pine-700">
          {line.quantity} × {formatMoney(line.unit_cents)}
        </p>
      </div>
      <div className="flex gap-2">
        <Button look="quiet" aria-label="One fewer" disabled={setQuantity.isPending} onClick={() => change(line.quantity - 1)}>
          −
        </Button>
        <Button
          look="quiet"
          aria-label="One more"
          disabled={setQuantity.isPending || line.quantity >= 99}
          onClick={() => change(line.quantity + 1)}
        >
          +
        </Button>
        <Button look="quiet" disabled={setQuantity.isPending} onClick={() => change(0)}>
          Remove
        </Button>
      </div>
      <p className="w-20 text-right font-semibold tabular-nums">{formatMoney(line.line_cents)}</p>
      {setQuantity.isError && (
        <div className="basis-full">
          <SomethingWentWrong />
        </div>
      )}
    </div>
  )
}

function CodeForm() {
  const [code, setCode] = useState('')
  const applyCode = useApplyCode()

  function apply(event: FormEvent) {
    event.preventDefault()
    applyCode.mutate(code)
  }

  return (
    <form noValidate onSubmit={apply} className="flex items-start gap-2">
      <TextField
        label="Discount code"
        autoComplete="off"
        autoCapitalize="characters"
        className="min-w-0 flex-1"
        value={code}
        onChange={(event) => setCode(event.target.value)}
        error={applyCode.error ? explainCode(applyCode.error) : undefined}
      />
      <Button type="submit" look="quiet" className="mt-6 py-2.5" disabled={applyCode.isPending}>
        Apply
      </Button>
    </form>
  )
}

function AppliedCode({ code, refused }: { code: string; refused: Refusal | null }) {
  const removeCode = useRemoveCode()
  return (
    <div className="flex flex-wrap items-center justify-between gap-2">
      {refused ? <FieldError>{explainRefusedCode(refused)}</FieldError> : <p role="status">{code} applied.</p>}
      <Button look="quiet" disabled={removeCode.isPending} onClick={() => removeCode.mutate()}>
        Remove {code}
      </Button>
      {removeCode.isError && <SomethingWentWrong />}
    </div>
  )
}

function explainCode(error: Error): string {
  return error instanceof ApiError ? explainRefusedCode(error.body) : wentWrong
}

function explainRefusedCode(refusal: Refusal): string {
  switch (refusal.error) {
    case 'unknown_code':
      return `${refusal.code} is not a discount code.`
    case 'code_needs_more':
      return `${refusal.code} needs a subtotal of ${formatMoney(Number(refusal.min_subtotal_cents))} or more.`
    case 'bad_code':
      return 'Enter a discount code.'
    default:
      return wentWrong
  }
}

const wentWrong = 'Something went wrong. Try again in a moment.'
