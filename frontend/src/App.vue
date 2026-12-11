<script setup lang="ts">
import { RouterLink, RouterView } from 'vue-router';
import LoginPanel from './components/LoginPanel.vue';
import { useSession } from './composables/useSession';

const { isAuthenticated, role, signIn, signOut } = useSession();
</script>

<template>
  <div class="app-shell">
    <header class="topbar">
      <div class="topbar-inner">
        <div class="brand">
          <span class="brand-dot" aria-hidden="true"></span>
          <span>PGSQL → FTP Backup</span>
        </div>

        <nav v-if="isAuthenticated" aria-label="Primary" class="nav-links">
          <RouterLink to="/" exact-active-class="nav-active">Dashboard</RouterLink>
          <RouterLink to="/config" exact-active-class="nav-active">Config &amp; Runbook</RouterLink>
        </nav>

        <div v-if="isAuthenticated" class="session-info">
          <span class="badge badge-role">Role: {{ role }}</span>
          <button type="button" class="btn btn-small" @click="signOut">Sign Out</button>
        </div>
      </div>
    </header>

    <main class="main-container">
      <LoginPanel v-if="!isAuthenticated" :on-sign-in="signIn" />
      <RouterView v-else />
    </main>
  </div>
</template>
