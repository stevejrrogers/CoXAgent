import { test, expect } from '@playwright/test';
import { ADMIN_USER, ADMIN_PASSWORD, signInAs } from './helpers-auth.mjs';

const USER = 'leavere2e';
const PASSWORD = 'LeaverPass_12345';

// Offboarding from the accounts screen: the person's open session dies with
// the lock, and unlocking lets them sign in again.
test('an admin locks and unlocks an account', async ({ page, playwright, baseURL }) => {
  await signInAs(page, ADMIN_USER, ADMIN_PASSWORD);
  const created = await page.request.post('/api/auth/users', {
    data: { username: USER, password: PASSWORD, role: 'ba' },
  });
  expect(created.status()).toBe(200);

  const leaver = await playwright.request.newContext({ baseURL });
  const signIn = () =>
    leaver.post('/api/auth/login', { data: { username: USER, password: PASSWORD } });
  const me = async () => (await leaver.get('/api/auth/me')).status();
  expect((await signIn()).status()).toBe(200);
  expect(await me()).toBe(200);

  await page.goto('/');
  await expect(page.locator('#user-badge')).toBeVisible();
  await page.evaluate(() => { (window as any).nav('settings'); (window as any).renderUsers(); });
  const row = page.locator('#usr-list .memrow', { hasText: USER });
  await row.locator('button[title="Lock account"]').dispatchEvent('click');
  await page.getByRole('button', { name: 'Lock', exact: true }).click();
  await expect(row.locator('.memlocked')).toHaveText('Locked');
  expect(await me()).toBe(401);
  expect((await signIn()).status()).toBe(401);

  await row.locator('button[title="Unlock account"]').dispatchEvent('click');
  await expect(row.locator('.memlocked')).toHaveCount(0);
  expect(await me()).toBe(401);
  expect((await signIn()).status()).toBe(200);
  await leaver.dispose();
});
