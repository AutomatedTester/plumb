import { HttpBackend } from '@angular/common/http';
import { render, screen } from '@testing-library/angular';
import userEvent from '@testing-library/user-event';
import { App } from '../app/app';
import { appConfig } from '../app/app.config';
import { FakeApi } from './fake-api';

/** Opens the whole shop at an address, as a browser does, in front of an API in memory. */
export async function openShop(address = '/', api = new FakeApi()) {
  const user = userEvent.setup();
  const { fixture } = await render(App, {
    providers: [...appConfig.providers, { provide: HttpBackend, useValue: api }],
    initialRoute: address,
  });
  const goTo = (page: 'Catalogue' | 'Basket' | 'Orders') =>
    user.click(screen.getByRole('link', { name: page }));
  return { api, user, goTo, close: () => fixture.destroy() };
}

/** The shop, with something in this browser's basket already. */
export async function openShopWith(items: Record<string, number>, address: string) {
  const api = new FakeApi();
  api.carts.set('1', { items: new Map(Object.entries(items)), code: null });
  localStorage.setItem('larkrise.cart', '1');
  return openShop(address, api);
}
