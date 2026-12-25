import { placeOrder } from '../../services/orders'

export default defineShopHandler(async (event) => {
  const checkout = await readChecked(event, checkoutSchema)
  const number = await placeOrder(useDb(), getBasketId(event), checkout, new Date(), queueReceipt)
  clearBasketId(event)
  setResponseStatus(event, 201)
  return { number }
})
