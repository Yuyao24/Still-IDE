import { describe, expect, it } from 'vitest'
import { updateProblem } from './updateProblem'

describe('why looking for an update failed', () => {
  it.each([
    ['error sending request for url (https://github.com/x/latest.json)', false, /You’re offline/],
    ['error sending request for url (https://github.com/x/latest.json)', true, /Couldn’t reach GitHub/],
    ['operation timed out', true, /Couldn’t reach GitHub/],
    ['Could not fetch a valid release JSON from the remote', true, /no update information right now/],
    ['None of the fallback platforms `["darwin-x86_64-app", "darwin-x86_64"]` were found in the response `platforms` object', true, /no version for this computer/],
    ['the platform `linux-aarch64` was not found in the response `platforms` object', true, /no version for this computer/],
    ['expected value at line 1 column 1', true, /^Couldn’t check for updates: expected value/],
  ])('%s (online: %s)', (error, online, said) => {
    expect(updateProblem(error, online)).toMatch(said)
    expect(updateProblem(new Error(error), online)).not.toMatch(/public/)
  })
})
