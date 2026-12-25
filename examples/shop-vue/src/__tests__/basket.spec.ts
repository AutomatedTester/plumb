import { screen } from '@testing-library/vue'
import { http, HttpResponse } from 'msw'
import { expect, it } from 'vitest'
import { api, server } from './api'
import { open } from './open'

const row = (name: string) => screen.findByRole('row', { name })

it('is empty to begin with', async () => {
  await open('/basket')
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
  expect(screen.queryByRole('link', { name: 'Check out' })).not.toBeInTheDocument()
})

it('is as an earlier visit left it, with VAT added', async () => {
  api.cart({ MUG: 2, 'BEANS-250': 1 })
  await open('/basket')
  expect(await row('Subtotal £32.50')).toBeVisible()
  expect(await row('VAT £6.50')).toBeVisible()
  expect(await row('Total £39.00')).toBeVisible()
})

it('is empty when the shop has forgotten it', async () => {
  api.cart({ MUG: 2 })
  api.forgetCarts()
  await open('/basket')
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
  expect(localStorage.getItem('fieldcup:cart')).toBeFalsy()
})

it('adds up quick taps', async () => {
  api.cart({ MUG: 1 })
  const { user } = await open('/basket')
  const more = await screen.findByRole('button', { name: 'One more' })
  await Promise.all([user.click(more), user.click(more), user.click(more)])
  expect(await screen.findByText('4 × £12.00')).toBeVisible()
})

it('loses a line at one fewer than one, and at Remove', async () => {
  api.cart({ MUG: 1, 'BEANS-250': 3 })
  const { user } = await open('/basket')
  await user.click((await screen.findAllByRole('button', { name: 'One fewer' }))[0]!)
  await expect.poll(() => screen.queryByRole('group', { name: 'Enamel mug' })).toBeNull()
  await user.click(screen.getByRole('button', { name: 'Remove' }))
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
})

it('takes a code whatever its case, until it is removed', async () => {
  api.cart({ MUG: 2, 'BEANS-250': 1 })
  const { user } = await open('/basket')
  await user.type(await screen.findByRole('textbox', { name: 'Discount code' }), ' welcome10 ')
  await user.click(screen.getByRole('button', { name: 'Apply' }))
  expect(await screen.findByText('WELCOME10 applied.')).toBeVisible()
  expect(await row('Discount WELCOME10 (10%) −£3.25')).toBeVisible()
  await user.click(screen.getByRole('button', { name: 'Remove WELCOME10' }))
  expect(await screen.findByRole('textbox', { name: 'Discount code' })).toHaveValue('')
  expect(await row('Total £39.00')).toBeVisible()
})

it.each([
  ['', 'Enter a discount code.'],
  ['nope', 'NOPE is not a discount code.'],
  ['BULK', 'BULK needs a subtotal of £50.00 or more.'],
])('says why the code “%s” does not apply', async (code, reason) => {
  api.cart({ MUG: 1 })
  const { user } = await open('/basket')
  const box = await screen.findByRole('textbox', { name: 'Discount code' })
  if (code) await user.type(box, code)
  await user.click(screen.getByRole('button', { name: 'Apply' }))
  expect(await screen.findByText(reason)).toBeVisible()
  expect(box).toHaveAccessibleDescription(reason)
})

it('says when a code it has stops applying', async () => {
  api.cart({ MUG: 1 }, 'BULK')
  await open('/basket')
  expect(await screen.findByText('BULK needs a subtotal of £50.00 or more.')).toBeVisible()
  expect(screen.getByRole('button', { name: 'Remove BULK' })).toBeVisible()
  expect(screen.queryByText('BULK applied.')).not.toBeInTheDocument()
})

it('keeps what it had when a change cannot be made', async () => {
  api.cart({ MUG: 1 })
  server.use(http.put('/api/carts/:id/items/:sku', () => HttpResponse.error()))
  const { user } = await open('/basket')
  await user.click(await screen.findByRole('button', { name: 'One more' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong.')
  expect(screen.getByText('1 × £12.00')).toBeVisible()
})
