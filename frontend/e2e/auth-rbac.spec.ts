import { expect, test } from '@playwright/test';
import { DashboardPage, VIEWER_TOKEN } from './support/dashboardPage';

test.describe('Authentication & RBAC', () => {
  test('DASH-01: unauthenticated API is rejected and login validates/recovers on bad token', async ({
    page,
    request,
  }) => {
    const unauth = await request.get('/api/v1/backups/overview');
    expect(unauth.status()).toBe(401);

    const dash = new DashboardPage(page);
    await dash.gotoHome();
    await expect(page.getByRole('heading', { name: 'PostgreSQL → FTP Backup Panel' })).toBeVisible();

    await page.getByRole('button', { name: 'Sign In' }).click();
    await expect(page.getByRole('alert')).toContainText('Enter your operator or viewer bearer token.');

    await dash.signIn('wrong-invalid-token-12345');
    await expect(page.getByRole('alert')).toContainText('Invalid bearer token');
    await expect(page.getByLabel('Operator Bearer Token')).toBeVisible();
  });

  test('DASH-04: viewer role is read-only in UI and receives 403 on direct POST trigger', async ({
    page,
    request,
  }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsViewer();

    await expect(page.getByText('read-only')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Run Manual Backup' })).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Run Scheduled Check' })).toHaveCount(0);

    const beforeRuns = await request.get('/api/v1/backups/runs', {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
    });
    expect(beforeRuns.status()).toBe(200);
    const beforeCount = ((await beforeRuns.json()) as { total: number }).total;

    const forbidden = await request.post('/api/v1/backups/trigger', {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
      data: { trigger: 'manual' },
    });
    expect(forbidden.status()).toBe(403);

    const cancelForbidden = await request.post('/api/v1/backups/runs/1/cancel', {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
      data: { confirm_worker_stopped: false },
    });
    expect(cancelForbidden.status()).toBe(403);

    const afterRuns = await request.get('/api/v1/backups/runs', {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
    });
    expect(((await afterRuns.json()) as { total: number }).total).toBe(beforeCount);
  });

  test('DASH-07: sign out clears sessionStorage and restores login gate', async ({ page }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsAdmin();

    await page.getByRole('button', { name: 'Sign Out' }).click();
    await expect(page.getByRole('heading', { name: 'PostgreSQL → FTP Backup Panel' })).toBeVisible();

    const stored = await page.evaluate(() => sessionStorage.getItem('pg_ftp_dashboard_token'));
    expect(stored).toBeNull();
  });
});
