<script setup lang="ts">
import { RouterView } from 'vue-router'
import AppHeader from '@/components/AppHeader.vue'
</script>

<template>
  <AppHeader />
  <main class="page" tabindex="-1">
    <RouterView v-slot="{ Component, route }">
      <component :is="Component" :key="route.path" />
    </RouterView>
  </main>
  <footer class="footer">
    <p>Fieldcup Coffee. Roasted on Tuesdays, posted on Wednesdays.</p>
  </footer>
</template>

<style scoped>
.page {
  width: min(100% - 2.5rem, 68rem);
  margin: 0 auto;
  padding: 3rem 0 5rem;
}

.page:focus {
  outline: none;
}

.footer {
  border-top: 1px solid var(--line);
  padding: 1.5rem;
  color: var(--ink-soft);
  font-size: 0.875rem;
  text-align: center;
}
</style>
