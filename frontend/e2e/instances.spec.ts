import { expect, test } from '@playwright/test';
import { ADMIN_TOKEN, DashboardPage, VIEWER_TOKEN } from './support/dashboardPage';

test.describe('Local PostgreSQL Instance Discovery & Management', () => {
  test('DASH-12: admin scans local PostgreSQL instances, tests connection, saves, reloads, rejects bad auth, and removes', async ({
    page,
    request,
  }) => {
    // Ensure clean starting state for extra_pg
    const listBefore = await request.get('/api/v1/backups/instances', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    const listJson = (await listBefore.json()) as { instances: Array<{ id: number }> };
    for (const item of listJson.instances) {
      await request.delete(`/api/v1/backups/instances/${item.id}`, {
        headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
      });
    }

    const dash = new DashboardPage(page);
    await dash.signInAsAdmin();
    await page.getByRole('link', { name: 'Config & Runbook' }).click();

    const card = page.getByRole('region', { name: 'Local PostgreSQL Instances' });
    await expect(card).toBeVisible();

    // Scan local PostgreSQL instances
    const scanWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/instances/discover') &&
        res.request().method() === 'POST',
    );
    await card.getByRole('button', { name: 'Scan Local PostgreSQL Instances' }).click();
    expect((await scanWait).status()).toBe(200);
    await expect(card.getByRole('status')).toContainText('Scan complete:');
    await expect(card.getByText('127.0.0.1:55433', { exact: true })).toBeVisible();

    // Fill, test, and save extra_pg instance
    await card.getByLabel('Instance Label').fill('extra_pg');
    await card.getByLabel('Instance Host').fill('127.0.0.1');
    await card.getByLabel('Instance Port').fill('55433');
    await card.getByLabel('Instance Username').fill('loco');
    await card.getByLabel('Instance Password').fill('loco');

    const testOkWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/instances/test') &&
        res.request().method() === 'POST',
    );
    await card.getByRole('button', { name: 'Test Connection' }).click();
    expect((await testOkWait).status()).toBe(200);
    await expect(card.getByRole('status')).toContainText('verified cluster dump privileges');

    const saveWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/instances') && res.request().method() === 'POST',
    );
    await card.getByRole('button', { name: 'Save Instance' }).click();
    expect((await saveWait).status()).toBe(200);
    await expect(card.getByLabel('Instance Password')).toHaveValue('');

    // Verify persistence across reload and zero password leak
    await page.reload();
    const row = card.getByRole('row', { name: /extra_pg/ });
    await expect(row).toBeVisible();

    // Wrong password test rejects cleanly without leaking secret
    await card.getByLabel('Instance Password').fill('wrong_pg_pw_ui_77');
    const testBadWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/instances/test') &&
        res.request().method() === 'POST',
    );
    await card.getByRole('button', { name: 'Test Connection' }).click();
    expect((await testBadWait).status()).toBe(502);
    const alertText = await card.getByRole('alert').innerText();
    expect(alertText).not.toContain('wrong_pg_pw_ui_77');

    // Remove registered extra instance
    const delWait = page.waitForResponse(
      (res) =>
        res.url().includes('/api/v1/backups/instances/') &&
        res.request().method() === 'DELETE',
    );
    await row.getByRole('button', { name: 'Remove' }).click();
    expect((await delWait).status()).toBe(200);
    await expect(row).toHaveCount(0);
  });

  test('DASH-13: viewer sees read-only PostgreSQL instances and receives 403 on mutations/scan', async ({
    page,
    request,
  }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsViewer();
    await page.getByRole('link', { name: 'Config & Runbook' }).click();

    const card = page.getByRole('region', { name: 'Local PostgreSQL Instances' });
    await expect(card).toBeVisible();
    await expect(
      card.getByText('Read-only: Admin token required to scan or register local PostgreSQL instances.'),
    ).toBeVisible();
    await expect(card.getByRole('button', { name: 'Scan Local PostgreSQL Instances' })).toHaveCount(
      0,
    );
    await expect(card.getByRole('button', { name: 'Save Instance' })).toHaveCount(0);

    expect(
      (
        await request.post('/api/v1/backups/instances/discover', {
          headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
        })
      ).status(),
    ).toBe(403);
    expect(
      (
        await request.post('/api/v1/backups/instances', {
          headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
          data: {
            label: 'extra_pg',
            host: '127.0.0.1',
            port: 55433,
            username: 'loco',
            password: 'loco',
          },
        })
      ).status(),
    ).toBe(403);
  });
});
