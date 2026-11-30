import { expect, type Locator } from '@playwright/test';
import { DeleteDialog } from '../components/delete-dialog.ts';
import { AppPage } from './app-page.ts';

const COPIES_TAB = /^Identical files/;
const OUTDATED_TAB = /^Matches an old version/;

/**
 * Settings › Duplicates, `/settings/duplicates`: two tabs, identical files (shown first) and files
 * that match an old version of another file.
 */
export class DuplicatesPage extends AppPage {
  protected readonly path = '/settings/duplicates';

  get groups(): Locator {
    return this.page.locator('.duplicates__group');
  }

  get copies(): Locator {
    return this.page.locator('.duplicates__copy');
  }

  get noCopies(): Locator {
    return this.page.getByText('No identical files.');
  }

  /** The rows of the "Matches an old version" tab; empty while another tab is shown. */
  get outdated(): Locator {
    return this.page.getByRole('tabpanel', { name: OUTDATED_TAB }).locator('.node-table__row');
  }

  async expectLoaded() {
    await expect(this.tab(COPIES_TAB)).toBeVisible();
  }

  async showOutdated() {
    await this.tab(OUTDATED_TAB).click();
    await expect(this.tab(OUTDATED_TAB)).toHaveAttribute('aria-selected', 'true');
  }

  private tab(name: RegExp): Locator {
    return this.page.getByRole('tablist', { name: 'Show' }).getByRole('tab', { name });
  }

  /** The summary row of the group whose first file is `name`. */
  group(name: string): Locator {
    return this.groups.filter({ hasText: name });
  }

  /** The copy row of the expanded group living in `location`, e.g. `Home / Photos`. */
  copy(location: string): Locator {
    return this.copies.filter({ has: this.page.getByRole('link', { name: location, exact: true }) });
  }

  async expand(name: string) {
    const toggle = this.group(name).getByRole('button', { expanded: false });
    await toggle.click();
    await expect(this.group(name).getByRole('button', { expanded: true })).toBeVisible();
  }

  /** Bins every other copy of the group from the row of `row`. */
  async keepOnly(row: Locator): Promise<DeleteDialog> {
    await row.getByRole('button', { name: 'File actions' }).click();
    await this.page.getByRole('menuitem', { name: 'Keep only this' }).click();
    return new DeleteDialog(this.page);
  }

  async delete(row: Locator): Promise<DeleteDialog> {
    await row.getByRole('button', { name: 'File actions' }).click();
    await this.page.getByRole('menuitem', { name: 'Delete' }).click();
    return new DeleteDialog(this.page);
  }
}
