import tseslint from 'typescript-eslint'
import reactHooks from 'eslint-plugin-react-hooks'

// Lint is advisory for now: every rule from the shared configs is downgraded to a warning.
const warnOnly = config => ({
  ...config,
  rules: Object.fromEntries(Object.entries(config.rules ?? {}).map(([name, value]) =>
    [name, Array.isArray(value) ? ['warn', ...value.slice(1)] : value === 'off' || value === 0 ? value : 'warn'])),
})

export default [
  { ignores: ['dist/', 'src-tauri/', '.lt/', 'node_modules/', 'test-results/', 'playwright-report/', 'coverage/'] },
  ...tseslint.configs.recommended.map(warnOnly),
  warnOnly(reactHooks.configs.flat.recommended),
]
