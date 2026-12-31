import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [svelte()],
  // Keep Vite from clearing the screen and hiding Rust errors.
  clearScreen: false,
  server: {
    // Same as devUrl in `tauri.conf.json`.
    port: 1457,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**'] },
  },
});
