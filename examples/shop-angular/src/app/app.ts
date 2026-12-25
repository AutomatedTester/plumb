import { Component, ElementRef, inject, viewChild } from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { MatBadge } from '@angular/material/badge';
import { MatButton } from '@angular/material/button';
import { MatToolbar } from '@angular/material/toolbar';
import {
  NavigationEnd,
  Router,
  RouterLink,
  RouterLinkActive,
  RouterOutlet,
  UrlTree,
} from '@angular/router';
import { filter } from 'rxjs';
import { Basket } from './basket/basket';

@Component({
  selector: 'app-root',
  imports: [MatBadge, MatButton, MatToolbar, RouterLink, RouterLinkActive, RouterOutlet],
  templateUrl: './app.html',
  styleUrl: './app.scss',
})
export class App {
  protected readonly basket = inject(Basket);
  private readonly main = viewChild.required<ElementRef<HTMLElement>>('main');

  constructor() {
    // The first page keeps the browser's own focus. After that, a screen reader
    // is taken to each new page, as a full page load would.
    const router = inject(Router);
    router.events
      .pipe(
        filter((event) => event instanceof NavigationEnd),
        takeUntilDestroyed(),
      )
      .subscribe(() => {
        const { finalUrl, previousNavigation } = router.lastSuccessfulNavigation()!;
        const from = previousNavigation?.finalUrl;
        if (from && pathOf(router, from) !== pathOf(router, finalUrl!)) {
          this.main().nativeElement.focus({ preventScroll: true });
        }
      });
  }
}

/** An address without its query, so that a search does not count as a new page. */
function pathOf(router: Router, url: UrlTree): string {
  return router.serializeUrl(url).split(/[?#]/)[0];
}
