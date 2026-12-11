import { readFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';
import { ADMIN_TOKEN, DashboardPage, VIEWER_TOKEN } from './support/dashboardPage';

test.describe('Backup Direct Download & Correctness Verification', () => {
  test('DASH-14: admin verifies backup correctness and downloads valid .sql.gz archive directly', async ({
    page,
    context,
    request,
  }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsAdmin();
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);

    const triggered = await dash.triggerManualBackup();
    const runId = triggered.run_id;
    const details = await request.get(`/api/v1/backups/runs/${runId}`, {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });
    expect(details.ok()).toBe(true);
    const artifact = await details.json();
    await page.getByRole('button', { name: `Copy SHA-256 for run ${runId}` }).click();
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(artifact.sha256_hex);
    await page.getByRole('button', { name: `Copy remote path for run ${runId}` }).click();
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(artifact.remote_path);

    // 1. One-click Verify button in table opens RunDetailDialog & verifies FTP archive
    const verifyResPromise = page.waitForResponse(
      (res) =>
        res.url().endsWith(`/api/v1/backups/runs/${runId}/verify`) &&
        res.request().method() === 'POST',
    );
    await page.getByRole('button', { name: `Verify run ${runId}` }).click();
    const verifyRes = await verifyResPromise;
    expect(verifyRes.status()).toBe(200);

    const dialog = page.getByRole('dialog');
    await expect(dialog).toBeVisible();
    await expect(dialog.getByText(/Verified: size, SHA-256, gzip CRC/)).toBeVisible();
    await expect(dialog.getByText('Size Match: OK')).toBeVisible();
    await expect(dialog.getByText('SHA-256 Match: OK')).toBeVisible();
    await expect(dialog.getByText('Gzip Stream: OK')).toBeVisible();
    await expect(dialog.getByText('SQL Structure: OK')).toBeVisible();
    await expect(dialog.getByText(/Databases in archive \(\d+\):/)).toBeVisible();

    // 2. Direct archive download inside dialog serves valid gzip bytes (.sql.gz)
    const downloadPromise = page.waitForEvent('download');
    await dialog.getByRole('button', { name: 'Download Archive' }).click();
    const download = await downloadPromise;
    expect(download.suggestedFilename()).toMatch(/\.sql\.gz$/);

    const downloadedPath = await download.path();
    expect(downloadedPath).toBeTruthy();
    const fileBytes = readFileSync(downloadedPath as string);
    expect(fileBytes.length).toBeGreaterThan(20);
    expect(fileBytes[0]).toBe(0x1f);
    expect(fileBytes[1]).toBe(0x8b);

    await expect(
      dialog.getByRole('status').filter({ hasText: new RegExp(`^Downloaded .*run${runId}\\.sql\\.gz`) }),
    ).toBeVisible();

    // 3. Direct one-click Download button on table row also works
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);

    const rowDownloadPromise = page.waitForEvent('download');
    await page.getByRole('button', { name: `Download run ${runId}` }).click();
    const rowDownload = await rowDownloadPromise;
    expect(rowDownload.suggestedFilename()).toMatch(/\.sql\.gz$/);
  });

  test('DASH-15: viewer cannot download or verify backup archives in UI or API', async ({
    page,
    request,
  }) => {
    // Ensure at least one succeeded run exists for this session
    const seedRes = await request.post('/api/v1/backups/trigger', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
      data: { trigger: 'manual' },
    });
    expect(seedRes.status()).toBe(200);
    const seeded = (await seedRes.json()) as { run_id: number };
    const runId = seeded.run_id;

    const dash = new DashboardPage(page);
    await dash.signInAsViewer();

    await expect(page.getByRole('button', { name: `Verify run ${runId}` })).toHaveCount(0);
    await expect(page.getByRole('button', { name: `Download run ${runId}` })).toHaveCount(0);

    await page.getByRole('button', { name: `Inspect run ${runId}` }).click();
    const dialog = page.getByRole('dialog');
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole('button', { name: 'Verify Integrity' })).toHaveCount(0);
    await expect(dialog.getByRole('button', { name: 'Download Archive' })).toHaveCount(0);

    const dlForbidden = await request.get(`/api/v1/backups/runs/${runId}/download`, {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
    });
    expect(dlForbidden.status()).toBe(403);

    const verifyForbidden = await request.post(`/api/v1/backups/runs/${runId}/verify`, {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
    });
    expect(verifyForbidden.status()).toBe(403);
  });
});
