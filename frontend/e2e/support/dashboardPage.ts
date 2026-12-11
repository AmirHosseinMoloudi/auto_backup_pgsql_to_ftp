import { expect, Page } from '@playwright/test';

export const ADMIN_TOKEN = process.env.DASHBOARD_ADMIN_TOKEN ?? 'dev-admin-token-change-me';
export const VIEWER_TOKEN = process.env.DASHBOARD_VIEWER_TOKEN ?? 'dev-viewer-token-change-me';

export class DashboardPage {
  constructor(readonly page: Page) {}

  async gotoHome(): Promise<void> {
    await this.page.goto('/');
  }

  async signIn(token: string): Promise<void> {
    await this.page.getByLabel('Operator Bearer Token').fill(token);
    await this.page.getByRole('button', { name: 'Sign In' }).click();
  }

  async signInAsAdmin(): Promise<void> {
    await this.gotoHome();
    await this.signIn(ADMIN_TOKEN);
    await expect(this.page.getByText('Role: admin')).toBeVisible();
    await expect(this.page.getByRole('heading', { name: 'Backup Overview' })).toBeVisible();
  }

  async signInAsViewer(): Promise<void> {
    await this.gotoHome();
    await this.signIn(VIEWER_TOKEN);
    await expect(this.page.getByText('Role: viewer')).toBeVisible();
    await expect(this.page.getByRole('heading', { name: 'Backup Overview' })).toBeVisible();
  }

  async triggerManualBackup(): Promise<{ run_id: number }> {
    const responsePromise = this.page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/trigger') &&
        res.request().method() === 'POST',
    );
    await this.page.getByRole('button', { name: 'Run Manual Backup' }).click();
    const res = await responsePromise;
    expect(res.status()).toBe(200);
    return (await res.json()) as { run_id: number };
  }

  async triggerScheduledBackup(): Promise<{ outcome: string }> {
    const responsePromise = this.page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/v1/backups/trigger') &&
        res.request().method() === 'POST',
    );
    await this.page.getByRole('button', { name: 'Run Scheduled Check' }).click();
    const res = await responsePromise;
    expect(res.status()).toBe(200);
    return (await res.json()) as { outcome: string };
  }
}
