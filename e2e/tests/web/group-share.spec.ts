import { randomBytes } from 'node:crypto';
import { test, expect } from '../../fixtures/index.ts';
import { testFile } from '../../fixtures/paths.ts';
import { LoginPage, SharedWithMePage } from '../../clients/web/index.ts';

const unique = (prefix: string) => `${prefix}-${randomBytes(4).toString('hex')}`;

test('a file shared with a group opens for its members only', async ({ browser, page, users, api, admin }) => {
  const alice = await users.create('alice');
  const bob = await users.create('bob');
  const carol = await users.create('carol');
  const family = unique('Family');
  await admin.createGroup(family, [alice.id, bob.id]);
  await (await api.as(alice)).uploadFile(testFile('report.txt'));

  const files = await new LoginPage(page).signInAndWait(alice);
  const dialog = await files.openShareDialog('report.txt');
  await dialog.addGroup(family);
  await dialog.save();

  const bobPage = await (await browser.newContext()).newPage();
  await new LoginPage(bobPage).signInAndWait(bob);
  const shared = new SharedWithMePage(bobPage);
  await shared.goto();
  await expect(shared.row('report.txt')).toContainText(alice.username);
  expect(await (await api.as(carol)).sharedWithMe()).toEqual([]);
  expect(await (await api.as(alice)).sharedWithMe()).toEqual([]);

  const reopened = await files.openShareDialog('report.txt');
  await expect(reopened.people).toContainText(family);
  await expect(reopened.people).toContainText('Added');
});

test('the people picker lists groups before users and shows one focus ring', async ({ page, users, api, admin }) => {
  const suffix = randomBytes(4).toString('hex');
  const alice = await users.create('alice');
  const person = await users.create(`aa-${suffix}`);
  const group = `zz-${suffix}`;
  await admin.createGroup(group, []);
  await (await api.as(alice)).uploadFile(testFile('report.txt'));

  const files = await new LoginPage(page).signInAndWait(alice);
  const dialog = await files.openShareDialog('report.txt');
  await dialog.openPicker();
  await dialog.pickerSearch.fill(suffix);

  const rows = dialog.picker.getByRole('listitem');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText(group);
  await expect(rows.nth(0).locator('.icon')).toHaveText('group');
  await expect(rows.nth(1)).toContainText(person.username);
  await expect(rows.nth(1).locator('.icon')).toHaveText('person');
  await expect(dialog.pickerSearch).toBeFocused();
  await expect(dialog.pickerSearch).toHaveCSS('box-shadow', 'none');
});
