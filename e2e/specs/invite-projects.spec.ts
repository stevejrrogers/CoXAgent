// CXA-B159: "Assign to projects" in the Add-team-member dialog uses the app's
// pill chips. Each chip is a label around a real checkbox, which keeps it
// reachable by keyboard and screen reader.
import { test, expect, Page } from '@playwright/test';

declare function openInvite(): Promise<void>;

async function openDialog(page: Page) {
  await page.goto('/');
  await page.waitForFunction(() => document.querySelectorAll('#usr-projpick').length === 1);
  await page.evaluate(() => openInvite());
  const dialog = page.locator('#ov-invite');
  await expect(dialog.getByRole('heading', { name: 'Add team member' })).toBeVisible();
  return dialog;
}

test('projects are offered as pill chips that toggle', async ({ page }) => {
  const dialog = await openDialog(page);
  const chip = dialog.locator('.uprojchk').first();
  await expect(chip).toBeVisible();
  await expect(chip).toHaveCSS('border-radius', '20px');

  const box = chip.getByRole('checkbox');
  await expect(box).not.toBeChecked();
  const idle = await chip.evaluate((el) => getComputedStyle(el).backgroundColor);
  await chip.click();
  await expect(box).toBeChecked();
  await expect(chip).not.toHaveCSS('background-color', idle);
});

test('a chip can be toggled from the keyboard', async ({ page }) => {
  const dialog = await openDialog(page);
  const box = dialog.getByRole('checkbox').first();
  await box.focus();
  await page.keyboard.press('Space');
  await expect(box).toBeChecked();
});
