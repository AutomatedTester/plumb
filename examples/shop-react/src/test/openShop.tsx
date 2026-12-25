import { QueryClientProvider } from '@tanstack/react-query'
import { render } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { StrictMode } from 'react'
import { createMemoryRouter } from 'react-router'
import { RouterProvider } from 'react-router/dom'
import { createQueryClient } from '../api/queryClient'
import { routes } from '../routes'

/** Opens the shop at an address, as a browser that may have been there before. */
export function openShop(path = '/', { state }: { state?: unknown } = {}) {
  const queryClient = createQueryClient()
  // Tried as often as in the browser, without the waits in between.
  queryClient.setDefaultOptions({ queries: { ...queryClient.getDefaultOptions().queries, retryDelay: 0 } })
  const url = new URL(path, 'http://shop')
  const router = createMemoryRouter(routes, {
    initialEntries: [{ pathname: url.pathname, search: url.search, state }],
  })
  const { unmount } = render(
    <StrictMode>
      <QueryClientProvider client={queryClient}>
        <RouterProvider router={router} />
      </QueryClientProvider>
    </StrictMode>,
  )
  return { user: userEvent.setup(), router, close: unmount }
}
