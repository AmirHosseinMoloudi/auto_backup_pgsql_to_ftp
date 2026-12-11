import { expect, test } from '@playwright/test';
import { ADMIN_TOKEN, DashboardPage, VIEWER_TOKEN } from './support/dashboardPage';

test.describe('Admin Cron Schedule Management', () => {
  test('DASH-08: admin builds, previews, saves, reloads, validates invalid cron, and resets schedule', async ({
    page,
    request,
  }) => {
    await request.delete('/api/v1/backups/schedule', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });

    const dash = new DashboardPage(page);
    await dash.signInAsAdmin();

    // Jump straight from Overview's Schedule & Targets card
    await page.getByRole('link', { name: 'Edit Schedule' }).click();
    const scheduleCard = page.getByRole('region', { name: 'Automated Backup Schedule' });
    await expect(scheduleCard).toBeVisible();
    await expect(scheduleCard.getByText('Config Default', { exact: true })).toBeVisible();

    // Pick quick preset then customize timezone + hour/minute visually
    await scheduleCard.getByRole('button', { name: 'Weekdays 02:00' }).click();
    await scheduleCard.getByLabel('Schedule Timezone').selectOption('Asia/Tehran');
    const previewWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/schedule/preview') &&
        res.request().method() === 'POST',
    );
    await scheduleCard.getByLabel('Hour').selectOption('4');
    await scheduleCard.getByLabel('Minute').selectOption('30');
    const previewRes = await previewWait;
    expect(previewRes.status()).toBe(200);

    await expect(
      scheduleCard.getByText('Live Preview: Weekdays (Mon–Fri) at 04:30 Asia/Tehran'),
    ).toBeVisible();

    // Save schedule and verify persistence across reload + Dashboard page
    const saveWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/schedule') && res.request().method() === 'PUT',
    );
    await scheduleCard.getByRole('button', { name: 'Save Schedule' }).click();
    const saveRes = await saveWait;
    expect(saveRes.status()).toBe(200);

    await expect(scheduleCard.getByText('Custom Override', { exact: true })).toBeVisible();
    await expect(scheduleCard.getByRole('status')).toContainText(
      'Changes take effect immediately without restarting.',
    );

    await page.reload();
    await expect(scheduleCard.getByText('Custom Override', { exact: true })).toBeVisible();
    await expect(scheduleCard.getByLabel('Schedule Timezone')).toHaveValue('Asia/Tehran');
    await expect(
      scheduleCard.locator('.schedule-summary').getByText('Weekdays (Mon–Fri) at 04:30 Asia/Tehran'),
    ).toBeVisible();

    // Confirm Dashboard displays updated schedule
    await page.getByRole('link', { name: 'Dashboard' }).click();
    await expect(page.getByText('Weekdays (Mon–Fri) at 04:30 Asia/Tehran')).toBeVisible();
    await page.getByRole('link', { name: 'Edit Schedule' }).click();

    // Custom cron mode rejects invalid wildcard seconds
    await scheduleCard.getByLabel('Frequency').selectOption('custom');
    const invalidPreviewWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/schedule/preview') &&
        res.request().method() === 'POST',
    );
    await scheduleCard.getByLabel('Custom Cron (6-field)').fill('* 0 2 * * *');
    const invalidPreview = await invalidPreviewWait;
    expect(invalidPreview.status()).toBe(400);
    await expect(scheduleCard.getByRole('alert')).toContainText('seconds field');
    await expect(scheduleCard.getByRole('button', { name: 'Save Schedule' })).toBeDisabled();

    // Reset cleanly back to config default
    const resetWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/schedule') && res.request().method() === 'DELETE',
    );
    await scheduleCard.getByRole('button', { name: /Reset to Default/ }).click();
    const resetRes = await resetWait;
    expect(resetRes.status()).toBe(200);
    await expect(scheduleCard.getByText('Config Default', { exact: true })).toBeVisible();
  });

  test('DASH-09: viewer sees read-only schedule and receives 403 on schedule mutations', async ({
    page,
    request,
  }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsViewer();

    await expect(page.getByRole('link', { name: 'Edit Schedule' })).toHaveCount(0);
    await page.getByRole('link', { name: 'Config & Runbook' }).click();
    await expect(page.getByRole('heading', { name: 'Automated Backup Schedule' })).toBeVisible();
    await expect(page.getByText('Read-only: Admin token required to change schedule.')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Save Schedule' })).toHaveCount(0);

    const putRes = await request.put('/api/v1/backups/schedule', {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
      data: { cron_expr: '0 0 3 * * *' },
    });
    expect(putRes.status()).toBe(403);

    const delRes = await request.delete('/api/v1/backups/schedule', {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
    });
    expect(delRes.status()).toBe(403);
  });
});
