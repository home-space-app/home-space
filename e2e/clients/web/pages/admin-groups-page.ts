import { expect, type Locator } from '@playwright/test';
import { AppPage } from './app-page.ts';

export class AdminGroupsPage extends AppPage {
  protected readonly path = '/admin/groups';

  async expectLoaded() {
    await expect(this.page.getByRole('searchbox', { name: 'Search groups' })).toBeVisible();
  }

  row(name: string): Locator {
    return this.page
      .locator('tr')
      .filter({ has: this.page.locator('.user-cell__name').getByText(name, { exact: true }) });
  }

  members(name: string): Locator {
    return this.row(name).getByRole('listitem');
  }

  async create(name: string) {
    await this.page.getByRole('button', { name: 'New group' }).click();
    const dialog = this.page.getByRole('dialog', { name: 'New group' });
    await dialog.getByLabel('Name').fill(name);
    await dialog.getByRole('button', { name: 'Create group' }).click();
  }

  async openMembers(name: string): Promise<Locator> {
    await this.row(name).getByRole('button', { name: 'Members' }).click();
    return this.page.getByRole('dialog', { name: `Members of ${name}` });
  }

  async unassign(name: string, username: string) {
    await this.row(name).getByRole('button', { name: `Remove ${username}` }).click();
  }

  async delete(name: string) {
    await this.row(name).getByRole('button', { name: 'Group actions' }).click();
    await this.page.getByRole('menuitem', { name: 'Delete', exact: true }).click();
    await this.page
      .getByRole('alertdialog', { name: `Delete ${name}?` })
      .getByRole('button', { name: 'Delete group' })
      .click();
  }
}
