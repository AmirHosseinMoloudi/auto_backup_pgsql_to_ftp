import { createRouter, createWebHistory } from 'vue-router';
import ConfigView from './views/ConfigView.vue';
import DashboardView from './views/DashboardView.vue';

export const router = createRouter({
  history: createWebHistory(),
  routes: [
    { path: '/', name: 'dashboard', component: DashboardView },
    { path: '/config', name: 'config', component: ConfigView },
    { path: '/:pathMatch(.*)*', redirect: '/' },
  ],
});
