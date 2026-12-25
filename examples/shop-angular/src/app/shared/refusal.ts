import { HttpErrorResponse } from '@angular/common/http';

/** What the API answers when it will not do something: which rule, and what about it. */
export interface Refusal {
  error: string;
  code?: string;
  min_subtotal_cents?: number;
  order?: number;
  fields?: string[];
  card?: { brand: string; last4: string; expiry: string };
}

/** The API's refusal in `error`, when it is one of `rules`. */
export function refusalOf(error: unknown, ...rules: string[]): Refusal | undefined {
  if (!(error instanceof HttpErrorResponse)) return undefined;
  const body = error.error as Partial<Refusal> | null;
  return typeof body?.error === 'string' && rules.includes(body.error)
    ? (body as Refusal)
    : undefined;
}
