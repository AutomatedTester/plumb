import { TestBed } from '@angular/core/testing';
import { screen, within } from '@testing-library/angular';
import { openShop, openShopWith } from '../../testing/open-shop';

const row = (name: string) => screen.findByRole('row', { name });
const line = (name: string) => screen.findByRole('group', { name });

describe('the basket', () => {
  it('is empty at first', async () => {
    const { api } = await openShop('/basket');
    expect(await screen.findByText('Your basket is empty.')).toBeInTheDocument();
    expect(api.asked).toEqual([]);
  });

  it('is kept when the shop is closed and opened again', async () => {
    const { api, user, close } = await openShop('/products/enamel-mug');
    await user.click(await screen.findByRole('button', { name: 'Add to basket' }));
    await vi.waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('Added'));
    close();
    TestBed.resetTestingModule();
    await openShop('/basket', api);
    expect(within(await line('Enamel mug')).getByText('1 × £12.00')).toBeInTheDocument();
  });

  it('says what each line and the whole of it cost', async () => {
    await openShopWith({ MUG: 2, 'BEANS-250': 1 }, '/basket');
    expect(within(await line('Enamel mug')).getByText('£24.00')).toBeInTheDocument();
    expect(await row('Subtotal £32.50')).toBeInTheDocument();
    expect(await row('VAT £6.50')).toBeInTheDocument();
    expect(await row('Total £39.00')).toBeInTheDocument();
  });

  it('adds up quick taps, each from where the last one left it', async () => {
    const { api, user } = await openShopWith({ MUG: 1 }, '/basket');
    const more = within(await line('Enamel mug')).getByRole('button', { name: 'One more' });
    const answer = api.hold('PUT /api/carts/1/items/MUG');
    await user.click(more);
    await user.click(more);
    answer();
    expect(await screen.findByText('3 × £12.00')).toBeInTheDocument();
  });

  it('loses a line at one fewer than one, or when it is removed', async () => {
    const { user } = await openShopWith({ MUG: 1, 'BEANS-250': 4 }, '/basket');
    const mug = await line('Enamel mug');
    await user.click(within(mug).getByRole('button', { name: 'One fewer' }));
    await vi.waitFor(() => expect(mug).not.toBeInTheDocument());
    const beans = await line('House blend beans, 250 g');
    await user.click(within(beans).getByRole('button', { name: 'Remove' }));
    expect(await screen.findByText('Your basket is empty.')).toBeInTheDocument();
  });

  it('takes a code, whatever its case, and lets go of it', async () => {
    const { user } = await openShopWith({ MUG: 2, 'BEANS-250': 1 }, '/basket');
    await user.type(await screen.findByRole('textbox', { name: 'Discount code' }), ' welcome10');
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    expect(await screen.findByText('WELCOME10 applied.')).toBeInTheDocument();
    expect(await row('Discount WELCOME10 (10%) −£3.25')).toBeInTheDocument();
    expect(await row('Total £35.10')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Remove WELCOME10' }));
    expect(await screen.findByRole('textbox', { name: 'Discount code' })).toHaveValue('');
    expect(await row('Total £39.00')).toBeInTheDocument();
  });

  it('says why a code takes nothing off', async () => {
    const { user } = await openShopWith({ MUG: 1 }, '/basket');
    const code = await screen.findByRole('textbox', { name: 'Discount code' });
    const apply = screen.getByRole('button', { name: 'Apply' });
    await user.click(apply);
    expect(await screen.findByText('Enter a discount code.')).toBeInTheDocument();
    await user.type(code, 'NOPE');
    await user.click(apply);
    expect(await screen.findByText('NOPE is not a discount code.')).toBeInTheDocument();
    expect(code).toBeInvalid();
    await user.clear(code);
    await user.type(code, 'BULK');
    await user.click(apply);
    expect(await screen.findByText('BULK needs a subtotal of £50.00 or more.')).toBeInTheDocument();
    expect(screen.queryByText(/not a discount code/)).not.toBeInTheDocument();
    for (let mugs = 2; mugs <= 5; mugs++) {
      await user.click(screen.getByRole('button', { name: 'One more' }));
    }
    await screen.findByText('5 × £12.00');
    await user.click(apply);
    expect(await screen.findByText('BULK applied.')).toBeInTheDocument();
  });

  it('says when its code does not apply any more', async () => {
    const { api, user } = await openShopWith({ MUG: 5 }, '/');
    api.carts.get('1')!.code = 'BULK';
    await user.click(await screen.findByRole('link', { name: 'Basket' }));
    expect(await screen.findByText('BULK applied.')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'One fewer' }));
    expect(await screen.findByText('BULK needs a subtotal of £50.00 or more.')).toBeInTheDocument();
  });

  it('leads to the order when it was paid for in another tab', async () => {
    const { api, user } = await openShopWith({ MUG: 1 }, '/basket');
    const more = await screen.findByRole('button', { name: 'One more' });
    api.payElsewhere('1');
    await user.click(more);
    expect(await screen.findByText('Your basket is empty.')).toBeInTheDocument();
    await user.click(screen.getByRole('link', { name: 'Order 1001' }));
    expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeInTheDocument();
  });

  it('says when a change could not be made, and keeps what is there', async () => {
    const { api, user } = await openShopWith({ MUG: 1 }, '/basket');
    api.cut('PUT /api/carts/1/items/MUG');
    await user.click(await screen.findByRole('button', { name: 'One more' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong.');
    expect(screen.getByText('1 × £12.00')).toBeInTheDocument();
  });
});
