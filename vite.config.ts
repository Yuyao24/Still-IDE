import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwind from '@tailwindcss/vite'

export default defineConfig({
  // Component names stay readable in the details of the error screen.
  esbuild: { keepNames: true },
  plugins: [react(), tailwind()],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  // The core (React, CodeMirror with its language parsers, the Tauri API) is one chunk on purpose; everything
  // optional (the AI SDK, pdf.js, KaTeX, the terminal, Settings, Mermaid) loads on first use.
  build: { chunkSizeWarningLimit: 2200 },
})
