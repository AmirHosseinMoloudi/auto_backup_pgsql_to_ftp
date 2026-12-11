import { expect, test } from '@playwright/test';
import { ADMIN_TOKEN, DashboardPage, VIEWER_TOKEN } from './support/dashboardPage';

test.describe('Dashboard Operations & SPA Routing', () => {
  test('DASH-02: admin runs manual backup, verifies zero secret leak, reload durability, and detail dialog', async ({
    page,
    request,
  }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsAdmin();

    await expect(page.getByText('Plaintext FTP active:')).toBeVisible();
    const overviewRes = await request.get('/api/v1/backups/overview', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    const overviewText = await overviewRes.text();
    expect(overviewText).not.toContain('loco:loco@');
    expect(overviewText).not.toContain(ADMIN_TOKEN);

    const triggered = await dash.triggerManualBackup();
    const runRow = page.getByRole('row', { name: new RegExp(`#${triggered.run_id}\\b`) });
    await expect(page.getByRole('status').filter({ hasText: `run #${triggered.run_id}` })).toBeVisible();

    await page.reload();
    await expect(page.getByRole('heading', { name: 'Backup Overview' })).toBeVisible();
    await expect(runRow.getByRole('cell', { name: 'succeeded' })).toBeVisible();

    await page.getByRole('button', { name: `Inspect run ${triggered.run_id}` }).click();
    const dialog = page.getByRole('dialog');
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole('heading', { name: `Backup Run #${triggered.run_id}` })).toBeVisible();
    const activity = dialog.getByRole('list', { name: 'Backup activity' });
    await expect(activity.getByRole('listitem')).toHaveText([
      /Backup started/,
      /PostgreSQL archive created/,
      /FTP upload committed and backup completed/,
    ]);
    const detailPath = `/api/v1/backups/runs/${triggered.run_id}`;
    const anonymousRes = await request.get(detailPath);
    expect(anonymousRes.status()).toBe(401);
    const detailRes = await request.get(detailPath, {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
    });
    expect(detailRes.status()).toBe(200);
    const detail = await detailRes.json();
    expect(detail.status).toBe('succeeded');
    expect(Date.parse(detail.archive_ready_at)).toBeGreaterThanOrEqual(Date.parse(detail.started_at));
    expect(Date.parse(detail.finished_at)).toBeGreaterThanOrEqual(Date.parse(detail.archive_ready_at));
    await expect(dialog.getByText('Restore Runbook Commands')).toBeVisible();

    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
  });

  test('DASH-03: scheduled check is idempotent per UTC day across UI and API', async ({
    page,
    request,
  }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsAdmin();

    const first = await dash.triggerScheduledBackup();
    expect(first.outcome).toBe('succeeded');
    await expect(page.getByRole('status').filter({ hasText: 'Backup succeeded' })).toBeVisible();

    const second = await dash.triggerScheduledBackup();
    expect(second.outcome).toBe('skipped_already_done');
    await expect(
      page.getByRole('status').filter({ hasText: 'already completed for UTC period' }),
    ).toBeVisible();

    const runsRes = await request.get('/api/v1/backups/runs?trigger=scheduled&status=succeeded', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    expect(runsRes.status()).toBe(200);
    const body = (await runsRes.json()) as { total: number };
    expect(body.total).toBe(1);
  });

  test('DASH-05: filters, client-side /config SPA reload, missing asset 404, and API 404', async ({
    page,
    request,
  }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsAdmin();

    await page.getByLabel('Status').selectOption('failed');
    await expect(page.getByText('No backup runs match the current filters.')).toBeVisible();

    await page.getByLabel('Status').selectOption('succeeded');
    await expect(page.getByRole('heading', { name: /Backup Run History \([1-9]\d*\)/ })).toBeVisible();

    await page.getByRole('link', { name: 'Config & Runbook' }).click();
    await expect(page.getByRole('heading', { name: 'Configuration & Restore Guide' })).toBeVisible();
    await page.reload();
    await expect(page.getByRole('heading', { name: 'Configuration & Restore Guide' })).toBeVisible();

    const missingAsset = await request.get('/assets/does-not-exist-999.js');
    expect(missingAsset.status()).toBe(404);

    const missingApi = await request.get('/api/v1/nonexistent');
    expect(missingApi.status()).toBe(404);
    expect(await missingApi.text()).toContain('API route not found');
  });

  test('DASH-06: recovers gracefully after transient 503 failure', async ({ page }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsAdmin();

    let failOnce = true;
    await page.route('**/api/v1/backups/runs*', async (route) => {
      if (failOnce) {
        failOnce = false;
        await route.fulfill({
          status: 503,
          contentType: 'application/json',
          body: JSON.stringify({ error: 'simulated temporary outage' }),
        });
      } else {
        await route.continue();
      }
    });

    await page.getByRole('button', { name: 'Refresh' }).click();
    await expect(page.getByRole('alert')).toContainText('simulated temporary outage');

    await page.getByRole('button', { name: 'Retry' }).click();
    await expect(page.getByRole('alert')).toHaveCount(0);
    await expect(page.getByRole('heading', { name: /Backup Run History/ })).toBeVisible();
  });
});
