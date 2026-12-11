<script setup lang="ts">
import { ref } from 'vue';
import { ApiError } from '../api/backupApi';

const props = defineProps<{
  onSignIn: (token: string) => Promise<void>;
}>();

const tokenInput = ref('');
const submitting = ref(false);
const errorMessage = ref('');

async function submit(): Promise<void> {
  errorMessage.value = '';
  if (!tokenInput.value.trim()) {
    errorMessage.value = 'Enter your operator or viewer bearer token.';
    return;
  }
  submitting.value = true;
  try {
    await props.onSignIn(tokenInput.value);
    tokenInput.value = '';
  } catch (err) {
    if (err instanceof ApiError && err.status === 401) {
      errorMessage.value = 'Invalid bearer token. Check DASHBOARD_ADMIN_TOKEN or DASHBOARD_VIEWER_TOKEN.';
    } else if (err instanceof Error) {
      errorMessage.value = err.message;
    } else {
      errorMessage.value = 'Sign in failed.';
    }
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <section class="auth-card" aria-labelledby="auth-heading">
    <h1 id="auth-heading">PostgreSQL → FTP Backup Panel</h1>
    <p class="muted">
      Authenticate with an operator bearer token (<code>DASHBOARD_ADMIN_TOKEN</code> for
      read/trigger access, or <code>DASHBOARD_VIEWER_TOKEN</code> for read-only access).
    </p>

    <form class="auth-form" novalidate @submit.prevent="submit">
      <div class="field">
        <label for="dashboard-token">Operator Bearer Token</label>
        <input
          id="dashboard-token"
          v-model="tokenInput"
          type="password"
          autocomplete="off"
          placeholder="Paste bearer token"
          :disabled="submitting"
        />
      </div>

      <p v-if="errorMessage" role="alert" class="banner banner-error">
        {{ errorMessage }}
      </p>

      <button type="submit" class="btn btn-primary" :disabled="submitting">
        {{ submitting ? 'Verifying…' : 'Sign In' }}
      </button>
    </form>
  </section>
</template>
