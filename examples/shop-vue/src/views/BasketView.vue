<script setup lang="ts">
import { computed } from 'vue'
import { RouterLink } from 'vue-router'
import BasketLine from '@/components/BasketLine.vue'
import DiscountCode from '@/components/DiscountCode.vue'
import LoadError from '@/components/LoadError.vue'
import LoadingState from '@/components/LoadingState.vue'
import OrderSummary from '@/components/OrderSummary.vue'
import { useBasket, useChangeQuantity, useRemoveLine } from '@/queries/basket'

const { cart, lines, isPending, error, refetch } = useBasket()
const change = useChangeQuantity()
const remove = useRemoveLine()
const failed = computed(() => change.error.value ?? remove.error.value)
</script>

<template>
  <h1>Basket</h1>
  <LoadError v-if="error && !cart" :retry="refetch" />
  <LoadingState v-else-if="isPending" />
  <template v-else-if="!cart || lines.length === 0">
    <p>Your basket is empty.</p>
    <p><RouterLink :to="{ name: 'catalogue' }">Find something you like</RouterLink></p>
  </template>
  <div v-else class="split">
    <div>
      <LoadError v-if="failed" />
      <BasketLine
        v-for="line in lines"
        :key="line.sku"
        :line="line"
        @change="(by) => change.mutate({ sku: line.sku, by })"
        @remove="remove.mutate(line.sku)"
      />
    </div>
    <aside class="panel" aria-label="Your order">
      <OrderSummary :quote="cart.quote" />
      <DiscountCode :cart="cart" />
      <RouterLink class="button" :to="{ name: 'checkout' }">Check out</RouterLink>
    </aside>
  </div>
</template>
