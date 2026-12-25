import { Component, inject, signal } from '@angular/core';
import { MatButton } from '@angular/material/button';
import { MatCard, MatCardContent } from '@angular/material/card';
import { RouterLink } from '@angular/router';
import { Loading } from '../shared/loading';
import { OrderSummary } from '../shared/order-summary';
import { Problem } from '../shared/problem';
import { Basket } from './basket';
import { BasketLine } from './basket-line';
import { DiscountCode } from './discount-code';

@Component({
  selector: 'app-basket-page',
  imports: [
    BasketLine,
    DiscountCode,
    Loading,
    MatButton,
    MatCard,
    MatCardContent,
    OrderSummary,
    Problem,
    RouterLink,
  ],
  templateUrl: './basket-page.html',
  styleUrl: './basket-page.scss',
})
export class BasketPage {
  protected readonly basket = inject(Basket);
  protected readonly failed = signal(false);

  constructor() {
    this.basket.reload();
  }

  protected async change(change: Promise<void>): Promise<void> {
    this.failed.set(false);
    try {
      await change;
    } catch {
      this.failed.set(true);
    }
  }
}
