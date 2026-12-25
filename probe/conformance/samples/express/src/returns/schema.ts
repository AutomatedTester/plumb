import { z } from "zod";

export const NewReturn = z.object({
  order: z.int().positive(),
  email: z.email(),
  reason: z.enum(["damaged", "unwanted", "wrong_item"]),
  items: z
    .array(z.object({ sku: z.string().min(1), quantity: z.int().min(1).max(99) }))
    .min(1)
    .refine((items) => new Set(items.map((item) => item.sku)).size === items.length, "Each product can be listed once."),
});
export type NewReturn = z.infer<typeof NewReturn>;

export const ReturnId = z.coerce.number().int().positive();
export const ReturnQuery = z.object({ order: z.coerce.number().int().positive().optional() });

export interface Return extends NewReturn {
  id: number;
  status: "label_pending" | "awaiting_parcel" | "received";
  label_url: string | null;
  created_at: Date;
  received_at: Date | null;
}
