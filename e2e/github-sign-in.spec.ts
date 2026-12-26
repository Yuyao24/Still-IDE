import { expect, test } from '@playwright/test'
import { start } from './desktop'

test('signing in with GitHub needs no setup, also with a Client ID left from an earlier version', async ({ page }) => {
  await page.addInitScript(() => {
    window.replies = {
      git_identity: () => ({ name: '', email: '', everywhere: false }),
      github_sign_in_asks: () => false,
      github_device_start: args => { document.documentElement.dataset.clientId = args.clientId; return { id: 'flow', userCode: 'ABCD-1234', verificationUri: 'https://github.com/login/device', interval: 5, expiresIn: 900 } },
    }
  })
  await start(page, { githubClientId: 'Ov23liOldAppOfTheirs' })
  await page.keyboard.press('Control+,')
  await page.getByText('Git and GitHub', { exact: true }).click()
  await expect(page.getByText('OAuth app for browser sign-in')).toHaveCount(0)
  await page.getByRole('button', { name: 'Sign in with GitHub' }).click()
  await expect(page.getByText('ABCD-1234')).toBeVisible()
  await expect(page.locator('html')).toHaveAttribute('data-client-id', 'Ov23liK3HTPOi8uxJi94')
})
