import { randomBytes } from 'node:crypto';
import { test, expect } from '../../fixtures/index.ts';
import { ADMIN } from '../../fixtures/server.ts';
import { AdminGroupsPage, LoginPage } from '../../clients/web/index.ts';

const unique = (prefix: string) => `${prefix}-${randomBytes(4).toString('hex')}`;

test.beforeEach(async ({ page }) => {
  await new LoginPage(page).signInAndWait(ADMIN);
});

test('an administrator manages the members of a group and deletes it', async ({ page, users, admin }) => {
  const nina = await users.create('nina');
  const omar = await users.create('omar');
  const family = unique('Family');
  const groups = new AdminGroupsPage(page);
  await groups.goto();

  await groups.create(family);
  await expect(groups.row(family)).toContainText('No members');

  const dialog = await groups.openMembers(family);
  await dialog.getByRole('checkbox', { name: nina.username }).click();
  await dialog.getByRole('checkbox', { name: omar.username }).click();
  await expect(groups.members(family)).toHaveCount(2);
  await dialog.getByRole('button', { name: 'Done' }).click();

  await groups.unassign(family, nina.username);
  await expect(groups.members(family)).toHaveCount(1);
  await page.reload();
  await expect(groups.members(family)).toContainText([omar.username]);

  await groups.delete(family);
  await expect(groups.row(family)).toHaveCount(0);
  await page.reload();
  await groups.expectLoaded();
  await expect(groups.row(family)).toHaveCount(0);
  expect((await admin.accounts()).map((account) => account.username)).toContain(omar.username);
});

test('a group name that is taken is refused', async ({ page }) => {
  const friends = unique('Friends');
  const groups = new AdminGroupsPage(page);
  await groups.goto();
  await groups.create(friends);
  await expect(groups.row(friends)).toBeVisible();

  await groups.create(friends);

  await expect(page.getByRole('alert')).toHaveText('A group with this name already exists.');
});
