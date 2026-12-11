import { defineConfig, devices } from '@playwright/test';

const port = 5155;
const baseURL = `http://127.0.0.1:${port}`;

export default defineConfig({
  testDir: './e2e',
  fullyParallel: false,
  workers: 1,
  retries: 0,
  forbidOnly: Boolean(process.env.CI),
  reporter: [['list']],
  use: {
    baseURL,
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
  },
  projects: [
    {
      name: 'chromium',
      use: { ...devices['Desktop Chrome'] },
    },
  ],
  webServer: process.env.PW_SKIP_WEBSERVER
    ? undefined
    : {
        command: './target/debug/auto_backup_pgsql_to_ftp-cli start',
        cwd: '..',
        url: `${baseURL}/api/v1/health`,
        reuseExistingServer: false,
        timeout: 30_000,
        env: {
          ...process.env,
          LOCO_ENV: 'test',
          PORT: String(port),
          BINDING: '127.0.0.1',
          BACKUP_LABEL: 'pw_e2e',
          DASHBOARD_ADMIN_TOKEN: 'dev-admin-token-change-me',
          DASHBOARD_VIEWER_TOKEN: 'dev-viewer-token-change-me',
        },
      },
});
