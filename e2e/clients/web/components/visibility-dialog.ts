import { expect, type Locator, type Page } from '@playwright/test';

/** The "Who can see …?" dialog of a device. */
export class VisibilityDialog {
  readonly root: Locator;

  constructor(readonly page: Page) {
    this.root = page.getByRole('dialog', { name: /^Who can see/ });
  }

  /** The people picked, one chip each. */
  get chips(): Locator {
    return this.root.locator('.chip');
  }

  get picker(): Locator {
    // The picker is a popover, outside the dialog in the accessibility tree.
    return this.page.locator('#visibility-people');
  }

  async showToSpecificPeople() {
    await this.root.getByRole('radio', { name: /Visible to specific people/ }).check();
  }

  async addPerson(username: string) {
    await this.add(username, username);
  }

  async addGroup(name: string) {
    await this.add(name, `${name} (group)`);
  }

  async save() {
    await this.root.getByRole('button', { name: 'Save' }).click();
    await expect(this.root).toBeHidden();
  }

  async cancel() {
    await this.root.getByRole('button', { name: 'Cancel' }).click();
    await expect(this.root).toBeHidden();
  }

  private async add(name: string, checkbox: string) {
    await this.root.getByRole('button', { name: 'Add people' }).click();
    await this.picker.getByRole('searchbox', { name: 'Search people' }).fill(name);
    await this.picker.getByRole('checkbox', { name: checkbox, exact: true }).check();
    await this.page.keyboard.press('Escape');
    await expect(this.chips.filter({ hasText: name })).toBeVisible();
  }
}
