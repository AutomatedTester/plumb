import { screen, within } from '@testing-library/react'
import { delay, http, HttpResponse } from 'msw'
import { expect, test } from 'vitest'
import { openShop } from '../test/openShop'
import { server } from '../test/server'

test('lists the products with their prices, each linked to its page', async () => {
  const { user } = openShop()
  const list = await screen.findByRole('list', { name: 'Products' })
  expect(within(list).getAllByRole('listitem')).toHaveLength(2)
  expect(within(list).getByText('£8.50')).toBeVisible()
  await user.click(within(list).getByRole('link', { name: 'Enamel mug' }))
  expect(await screen.findByRole('heading', { name: 'Enamel mug' })).toBeVisible()
})

test('a search is in the address, so going back undoes it', async () => {
  const { user, router } = openShop()
  await user.type(await screen.findByRole('searchbox', { name: 'Search products' }), 'mug')
  await user.click(screen.getByRole('button', { name: 'Search' }))
  await expect.poll(() => screen.queryByRole('link', { name: /beans/ })).toBeNull()
  expect(screen.getByRole('link', { name: 'Enamel mug' })).toBeVisible()
  expect(router.state.location.search).toBe('?q=mug')

  await router.navigate(-1)
  expect(await screen.findByRole('link', { name: /beans/ })).toBeVisible()
  expect(screen.getByRole('searchbox')).toHaveValue('')
})

test('a search that finds nothing says so', async () => {
  openShop('/?q=teapot')
  expect(await screen.findByText('No products match “teapot”.')).toBeVisible()
  expect(screen.getByRole('searchbox')).toHaveValue('teapot')
})

test('says that it is loading', async () => {
  server.use(
    http.get('/api/products', async () => {
      await delay('infinite')
    }),
  )
  openShop()
  expect(await screen.findByRole('heading', { name: 'Catalogue' })).toBeVisible()
  expect(screen.getByText('Loading…')).toBeVisible()
})

test('a shop that cannot be reached is asked again, by itself and then by the customer', async () => {
  let asked = 0
  server.use(
    http.get('/api/products', () => {
      asked += 1
      return asked <= 3 ? HttpResponse.error() : undefined
    }),
  )
  const { user } = openShop()
  expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong. Try again in a moment.')
  expect(asked).toBe(3)
  await user.click(screen.getByRole('button', { name: 'Try again' }))
  expect(await screen.findByRole('link', { name: 'Enamel mug' })).toBeVisible()
  expect(screen.queryByRole('alert')).toBeNull()
})
