import { randomBytes } from 'node:crypto';
import { test, expect } from '../../fixtures/index.ts';
import { testFile } from '../../fixtures/paths.ts';
import { DevicesPage, LoginPage } from '../../clients/web/index.ts';

test('a device shown to a group takes files from its members', async ({ browser, page, users, api, admin }) => {
  const bob = await users.create('bob');
  const alice = await users.create('alice');
  const carol = await users.create('carol');
  const family = `Family-${randomBytes(4).toString('hex')}`;
  const group = await admin.createGroup(family, [alice.id]);

  await new LoginPage(page).signInAndWait(bob);
  const device = await (await api.as(bob)).claimDevice('web', 'Bob’s browser');
  const devices = new DevicesPage(page);
  await devices.goto();
  const dialog = await devices.openVisibilityDialog(devices.current);
  await dialog.showToSpecificPeople();
  await dialog.addPerson(carol.username);
  await dialog.addGroup(family);
  await expect(dialog.chips).toHaveCount(2);
  await expect(dialog.chips.nth(0).locator('.avatar')).toHaveText('group');
  await expect(dialog.chips.nth(1).locator('.avatar')).toHaveText('person');
  await dialog.save();
  await expect(devices.current).toContainText(`${family}, ${carol.username}`);

  const alicePage = await (await browser.newContext()).newPage();
  const files = await new LoginPage(alicePage).signInAndWait(alice);
  const sending = await files.openSendDialog();
  await sending.sendToUser([testFile('report.txt')], bob.username, device.name);

  const reopened = await devices.openVisibilityDialog(devices.current);
  await expect(reopened.chips.filter({ hasText: family })).toBeVisible();
  await reopened.cancel();

  await admin.deleteGroup(group.id);
  await expect(devices.current).not.toContainText(family);
});
