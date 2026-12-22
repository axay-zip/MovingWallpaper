import { defineConfig } from 'vitest/config'
import { svelte } from '@sveltejs/vite-plugin-svelte'
import { readFileSync } from 'node:fs'
import pkg from './package.json' with { type: 'json' }

// As the packages for Linux name it: the app's name in small letters.
const brand = readFileSync(new URL('../branding.toml', import.meta.url), 'utf8')
const command = /^name = "(.+)"$/m.exec(brand)![1].toLowerCase().replaceAll(' ', '-')

// Tauri serves the built files itself; the dev server is only for `tauri dev`.
export default defineConfig({
  plugins: [svelte()],
  define: { __APP_VERSION__: JSON.stringify(pkg.version), __APP_COMMAND__: JSON.stringify(command) },
  // The notices live at the top of the project.
  server: { port: 5174, strictPort: true, fs: { allow: ['..'] } },
  clearScreen: false,
  build: { target: 'es2022', outDir: 'dist', emptyOutDir: true },
  test: {
    environment: 'happy-dom',
    include: ['src/**/*.test.ts'],
  },
  resolve: process.env.VITEST ? { conditions: ['browser'] } : undefined,
})
