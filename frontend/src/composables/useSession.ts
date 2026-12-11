import { computed, ref } from 'vue';
import { ApiError, fetchAuthMe } from '../api/backupApi';
import { OperatorRole } from '../types/backup';

const TOKEN_STORAGE_KEY = 'pg_ftp_dashboard_token';
const ROLE_STORAGE_KEY = 'pg_ftp_dashboard_role';

const tokenRef = ref<string>(sessionStorage.getItem(TOKEN_STORAGE_KEY) ?? '');
const storedRole = sessionStorage.getItem(ROLE_STORAGE_KEY);
const roleRef = ref<OperatorRole | null>(
  storedRole === 'admin' || storedRole === 'viewer' ? storedRole : null,
);

export function useSession() {
  const isAuthenticated = computed(() => tokenRef.value.length > 0 && roleRef.value !== null);
  const canTrigger = computed(() => roleRef.value === 'admin');

  async function signIn(candidateToken: string): Promise<void> {
    const trimmed = candidateToken.trim();
    if (!trimmed) {
      throw new Error('Bearer token is required.');
    }
    const me = await fetchAuthMe(trimmed);
    tokenRef.value = trimmed;
    roleRef.value = me.role;
    sessionStorage.setItem(TOKEN_STORAGE_KEY, trimmed);
    sessionStorage.setItem(ROLE_STORAGE_KEY, me.role);
  }

  function signOut(): void {
    tokenRef.value = '';
    roleRef.value = null;
    sessionStorage.removeItem(TOKEN_STORAGE_KEY);
    sessionStorage.removeItem(ROLE_STORAGE_KEY);
  }

  function handleUnauthorized(err: unknown): boolean {
    if (err instanceof ApiError && err.status === 401) {
      signOut();
      return true;
    }
    return false;
  }

  return {
    token: tokenRef,
    role: roleRef,
    isAuthenticated,
    canTrigger,
    signIn,
    signOut,
    handleUnauthorized,
  };
}
