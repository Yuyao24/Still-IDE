import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwind from '@tailwindcss/vite'

export default defineConfig({
  // Component names stay readable in the details of the error screen.
  esbuild: { keepNames: true },
  plugins: [react(), tailwind()],
  // Mermaid would bring an older KaTeX of its own beside Still's.
  resolve: { dedupe: ['katex'] },
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  // Home (React, the Tauri API) is one chunk, and the project window (CodeMirror with its language parsers) another
  // that loads right after it. Everything optional (the AI SDK, pdf.js, KaTeX, the terminal, Settings, Mermaid)
  // loads on first use.
  build: { chunkSizeWarningLimit: 2200 },
})
