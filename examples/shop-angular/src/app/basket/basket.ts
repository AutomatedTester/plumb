import { HttpClient, httpResource } from '@angular/common/http';
import { computed, DOCUMENT, effect, inject, Service, signal } from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { firstValueFrom, fromEvent, Observable } from 'rxjs';
import { Quote } from '../shared/order-summary';
import { Refusal, refusalOf } from '../shared/refusal';

/** The most of one product a basket holds. */
export const MAX_QUANTITY = 99;

export interface Cart {
  id: number;
  code: string | null;
  /** Why the cart's code takes nothing off, when it does not apply any more. */
  code_refused: Refusal | null;
  quote: Quote;
}

export interface Delivery {
  name: string;
  address: string;
  town: string;
  postcode: string;
}

interface CartReply {
  cart: Cart;
}

const KEY = 'larkrise.cart';

/**
 * This browser's basket. The API keeps what is in it. The browser keeps which
 * cart it is, from the first thing added until it is paid for.
 */
@Service()
export class Basket {
  private readonly http = inject(HttpClient);
  private readonly window = inject(DOCUMENT).defaultView!;

  private readonly id = signal(this.window.localStorage.getItem(KEY));
  private readonly loaded = httpResource(() => (this.id() ? urlOf(this.id()!) : undefined), {
    parse: (body) => (body as CartReply).cart,
  });

  /** The cart: `null` when there is none, and `undefined` until it is known. */
  readonly cart = computed(() => {
    if (this.id() === null) return null;
    return this.loaded.hasValue() ? this.loaded.value() : undefined;
  });
  readonly lines = computed(() => this.cart()?.quote.lines ?? []);
  readonly count = computed(() => this.lines().reduce((sum, line) => sum + line.quantity, 0));
  readonly error = computed(() => (this.id() === null ? undefined : this.loaded.error()));

  /** The order that the last cart became in another tab, or that this one was not told of. */
  readonly paidElsewhere = signal<number | null>(null);

  constructor() {
    fromEvent<StorageEvent>(this.window, 'storage')
      .pipe(takeUntilDestroyed())
      .subscribe(({ key, newValue }) => {
        if (key === KEY) this.id.set(newValue);
      });
    // The API does not have it any more.
    effect(() => {
      if (refusalOf(this.loaded.error(), 'unknown_cart')) this.forget(this.id());
    });
  }

  /** Asks the API again: another tab may have changed it. */
  reload(): void {
    this.loaded.reload();
  }

  add(sku: string, quantity: number): Promise<void> {
    const body = { sku, quantity };
    return this.inTurn(async () => {
      const id = this.id();
      if (id !== null) {
        try {
          return await this.take(id, this.http.post<CartReply>(`${urlOf(id)}/items`, body));
        } catch (error) {
          if (!refusalOf(error, 'unknown_cart', 'cart_closed')) throw error;
        }
      }
      const { cart } = await firstValueFrom(this.http.post<CartReply>('/api/carts', null));
      const fresh = String(cart.id);
      this.remember(fresh);
      await this.take(fresh, this.http.post<CartReply>(`${urlOf(fresh)}/items`, body));
    });
  }

  /** Changes a line by so many, from what it holds by then, so that quick taps add up. */
  changeBy(sku: string, by: number): Promise<void> {
    return this.change((url) => {
      const line = this.lines().find((line) => line.sku === sku);
      const quantity = Math.min(Math.max((line?.quantity ?? 0) + by, 0), MAX_QUANTITY);
      return this.http.put<CartReply>(`${url}/items/${encodeURIComponent(sku)}`, { quantity });
    });
  }

  remove(sku: string): Promise<void> {
    return this.changeBy(sku, -MAX_QUANTITY);
  }

  applyCode(code: string): Promise<void> {
    return this.change((url) => this.http.put<CartReply>(`${url}/code`, { code }));
  }

  removeCode(): Promise<void> {
    return this.change((url) => this.http.delete<CartReply>(`${url}/code`));
  }

  /**
   * Pays for the basket, and gives its order's number. The basket stays until
   * `forget`, for the page that paid to be left first.
   */
  checkOut(card: number, delivery: Delivery): Promise<{ order: number; forget: () => void }> {
    return this.inTurn(async () => {
      const id = this.id();
      const forget = () => this.forget(id);
      try {
        const url = `${urlOf(id ?? '')}/checkout`;
        const reply = this.http.post<{ order: { number: number } }>(url, { card, delivery });
        return { order: (await firstValueFrom(reply)).order.number, forget };
      } catch (error) {
        // Paid for already, by a payment whose answer was lost or in another tab.
        const paid = refusalOf(error, 'cart_closed')?.order;
        if (paid !== undefined) return { order: paid, forget };
        if (refusalOf(error, 'cart_empty', 'unknown_cart')) this.reload();
        throw error;
      }
    });
  }

  private change(request: (url: string) => Observable<CartReply>): Promise<void> {
    return this.inTurn(async () => {
      const id = this.id();
      if (id === null) return;
      try {
        await this.take(id, request(urlOf(id)));
      } catch (error) {
        const over = refusalOf(error, 'unknown_cart', 'cart_closed');
        if (!over) throw error;
        this.paidElsewhere.set(over.order ?? null);
        this.forget(id);
      }
    });
  }

  private async take(id: string, reply: Observable<CartReply>): Promise<void> {
    const { cart } = await firstValueFrom(reply);
    if (this.id() === id) this.loaded.set(cart);
  }

  /** One change at a time, each from where the last one left the cart. */
  private inTurn<T>(change: () => Promise<T>): Promise<T> {
    const turn = this.last.then(change, change);
    this.last = turn.catch(() => undefined);
    return turn;
  }
  private last: Promise<unknown> = Promise.resolve();

  private remember(id: string): void {
    this.window.localStorage.setItem(KEY, id);
    this.paidElsewhere.set(null);
    this.id.set(id);
  }

  /** Lets go of a cart, unless another has taken its place. */
  private forget(id: string | null): void {
    if (this.id() !== id) return;
    this.window.localStorage.removeItem(KEY);
    this.id.set(null);
  }
}

function urlOf(id: string): string {
  return `/api/carts/${encodeURIComponent(id)}`;
}
