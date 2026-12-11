import { expect, test } from '@playwright/test';
import { ADMIN_TOKEN, DashboardPage, VIEWER_TOKEN } from './support/dashboardPage';

const DEFAULT_CFG_PAYLOAD = {
  ftp_host: '127.0.0.1',
  ftp_port: 2121,
  ftp_username: 'backup',
  ftp_password: null,
  ftp_remote_dir: '/backups',
  allow_insecure_plaintext: true,
  passive_nat_workaround: true,
  keep_last: 14,
  dump_timeout_secs: 120,
  connect_timeout_secs: 5,
  upload_timeout_secs: 60,
  max_attempts: 3,
  retry_base_delay_secs: 1,
  retry_max_delay_secs: 2,
};

test.describe('Admin FTP Endpoint & Policy Configuration', () => {
  test('DASH-10: admin tests FTP, saves policy override, verifies reload & zero password leak, rejects bad auth, and resets', async ({
    page,
    request,
  }) => {
    await request.delete('/api/v1/backups/config', {
      headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
    });

    const dash = new DashboardPage(page);
    await dash.signInAsAdmin();
    await page.getByRole('link', { name: 'Config & Runbook' }).click();

    const ftpCard = page.getByRole('region', {
      name: 'FTP Endpoint, Credentials & Backup Policy',
    });
    await expect(ftpCard).toBeVisible();
    await expect(ftpCard.getByText('Config Default', { exact: true })).toBeVisible();

    // Test live FTP connection
    const okTestWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/config/test-ftp') &&
        res.request().method() === 'POST',
    );
    await ftpCard.getByRole('button', { name: 'Test FTP Connection' }).click();
    expect((await okTestWait).status()).toBe(200);
    await expect(ftpCard.getByRole('status')).toContainText('Connected to 127.0.0.1:2121');

    // Save custom retention override + password and verify zero password leak & reload durability
    await ftpCard.getByLabel('Keep Last Backups').fill('7');
    await ftpCard.getByLabel('FTP Password').fill('backup');

    const saveWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/config') && res.request().method() === 'PUT',
    );
    await ftpCard.getByRole('button', { name: 'Save Settings' }).click();
    const saveRes = await saveWait;
    expect(saveRes.status()).toBe(200);

    await expect(ftpCard.getByText('Custom Override', { exact: true })).toBeVisible();
    await expect(ftpCard.getByLabel('FTP Password')).toHaveValue('');

    await page.reload();
    await expect(ftpCard.getByText('Custom Override', { exact: true })).toBeVisible();
    await expect(ftpCard.getByLabel('Keep Last Backups')).toHaveValue('7');

    await page.getByRole('link', { name: 'Dashboard' }).click();
    await expect(page.getByText('Keep last 7 succeeded backups')).toBeVisible();
    await page.getByRole('link', { name: 'Config & Runbook' }).click();

    // Test wrong password shows sanitized error without leaking secret
    await ftpCard.getByLabel('FTP Password').fill('wrong_pw_ui_secret_99');
    const badTestWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/config/test-ftp') &&
        res.request().method() === 'POST',
    );
    await ftpCard.getByRole('button', { name: 'Test FTP Connection' }).click();
    expect((await badTestWait).status()).toBe(502);
    const alertText = await ftpCard.getByRole('alert').innerText();
    expect(alertText).not.toContain('wrong_pw_ui_secret_99');
    await ftpCard.getByLabel('FTP Password').fill('');

    // Reset back to Config Default
    const resetWait = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/config') && res.request().method() === 'DELETE',
    );
    await ftpCard.getByRole('button', { name: 'Reset to Default' }).click();
    expect((await resetWait).status()).toBe(200);
    await expect(ftpCard.getByText('Config Default', { exact: true })).toBeVisible();
    await expect(ftpCard.getByLabel('Keep Last Backups')).toHaveValue('14');
  });

  test('DASH-11: viewer sees read-only FTP settings and receives 403 on mutations and test', async ({
    page,
    request,
  }) => {
    const dash = new DashboardPage(page);
    await dash.signInAsViewer();
    await page.getByRole('link', { name: 'Config & Runbook' }).click();

    const ftpCard = page.getByRole('region', {
      name: 'FTP Endpoint, Credentials & Backup Policy',
    });
    await expect(ftpCard).toBeVisible();
    await expect(
      ftpCard.getByText('Read-only: Admin token required to change FTP or backup settings.'),
    ).toBeVisible();
    await expect(ftpCard.getByRole('button', { name: 'Save Settings' })).toHaveCount(0);
    await expect(ftpCard.getByRole('button', { name: 'Test FTP Connection' })).toHaveCount(0);

    const putRes = await request.put('/api/v1/backups/config', {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
      data: DEFAULT_CFG_PAYLOAD,
    });
    expect(putRes.status()).toBe(403);

    const testRes = await request.post('/api/v1/backups/config/test-ftp', {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
      data: DEFAULT_CFG_PAYLOAD,
    });
    expect(testRes.status()).toBe(403);

    const delRes = await request.delete('/api/v1/backups/config', {
      headers: { Authorization: `Bearer ${VIEWER_TOKEN}` },
    });
    expect(delRes.status()).toBe(403);
  });
});
