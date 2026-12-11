import { expect, test } from '@playwright/test';
import { ADMIN_TOKEN, DashboardPage } from './support/dashboardPage';

test('DASH-16: failed history row starts a fresh backup and active rows offer progress', async ({
  page,
  context,
  request,
}) => {
  // Supply controlled history states to the browser. The backup action uses the live API.
  const history = {
    source_label: 'pw_e2e',
    trigger_kind: 'scheduled',
    period_date: '2026-01-01',
    started_at: '2026-01-01T00:00:00Z',
    finished_at: '2026-01-01T00:01:00Z',
    duration_ms: 60_000,
    remote_path: null,
    size_bytes: null,
    sha256_hex: null,
    pruned_at: null,
    archive_ready_at: null,
  };
  await page.route('**/api/v1/backups/runs?*', async (route) => {
    const response = await route.fetch();
    const list = await response.json();
    await route.fulfill({
      response,
      json: {
        ...list,
        items: [
          { ...history, id: 900001, status: 'failed', error_message: 'Fixture transfer failed' },
          { ...history, id: 900002, status: 'abandoned', error_message: 'Fixture lease expired' },
          { ...history, id: 900003, status: 'running', finished_at: null, error_message: null },
          {
            ...history,
            id: 900004,
            status: 'succeeded',
            error_message: null,
            pruned_at: '2026-01-03T00:00:00Z',
            remote_path: '/backups/pw_e2e/run900004.sql.gz',
            sha256_hex: 'a'.repeat(64),
            size_bytes: 4096,
          },
          ...list.items,
        ],
      },
    });
  });

  const dash = new DashboardPage(page);
  await dash.signInAsViewer();
  await expect(page.getByRole('row', { name: /#900001/ })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Run a new backup after run 900001' })).toHaveCount(0);
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.getByRole('button', { name: 'Copy error for run 900001' }).click();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe('Fixture transfer failed');
  await page.getByRole('button', { name: 'Sign Out' }).click();
  await dash.signIn(ADMIN_TOKEN);

  await expect(page.getByRole('button', { name: 'View progress for run 900003' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Run a new backup after run 900003' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Run a new backup after run 900002' })).toBeVisible();
  const prunedRow = page.getByRole('row', { name: /#900004/ });
  await expect(prunedRow.getByRole('button', { name: 'Inspect run 900004' })).toBeVisible();
  await expect(prunedRow.getByRole('button', { name: 'Download run 900004' })).toHaveCount(0);
  await expect(prunedRow.getByRole('button', { name: 'Verify run 900004' })).toHaveCount(0);
  const responsePromise = page.waitForResponse(
    (response) => response.url().endsWith('/api/v1/backups/trigger') && response.request().method() === 'POST',
  );
  await page.getByRole('button', { name: 'Run a new backup after run 900001' }).click();
  const response = await responsePromise;
  expect(response.status()).toBe(200);
  expect(response.request().postDataJSON()).toEqual({ trigger: 'manual' });
  const started = await response.json();
  expect(started.outcome).toBe('succeeded');
  await expect(page.getByRole('status').filter({ hasText: `Backup #${started.run_id} succeeded` })).toBeVisible();

  const verified = await request.get(`/api/v1/backups/runs/${started.run_id}`, {
    headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
  });
  expect(verified.ok()).toBe(true);
  expect(await verified.json()).toMatchObject({ status: 'succeeded', trigger_kind: 'manual' });
});
