import { readFileSync } from 'node:fs';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

const pkgVersion = (() => {
  try {
    const raw = readFileSync(new URL('./package.json', import.meta.url), 'utf8');
    const parsed = JSON.parse(raw) as { version?: unknown };
    return typeof parsed.version === 'string' && parsed.version.trim()
      ? parsed.version.trim()
      : '0.0.0';
  } catch {
    return '0.0.0';
  }
})();

const host = process.env.TAURI_DEV_HOST;
const rawDevPort = process.env.KEEL_DEV_PORT;
const parsedDevPort = rawDevPort ? Number.parseInt(rawDevPort, 10) : Number.NaN;
const hasExplicitDevPort =
  Number.isInteger(parsedDevPort) && parsedDevPort > 0 && parsedDevPort < 65536;
const devPort = hasExplicitDevPort ? parsedDevPort : 5173;

export default defineConfig({
  plugins: [react()],
  define: {
    __KEEL_APP_VERSION__: JSON.stringify(pkgVersion),
  },
  clearScreen: false,
  server: {
    port: devPort,
    strictPort: hasExplicitDevPort,
    host: host || '127.0.0.1',
    hmr: host
      ? {
          protocol: 'ws',
          host,
          port: devPort + 100,
        }
      : undefined,
    watch: {
      ignored: ['**/src-tauri/**'],
    },
  },
  envPrefix: ['VITE_', 'TAURI_ENV_*'],
  build: {
    target: process.env.TAURI_ENV_PLATFORM === 'windows' ? 'chrome105' : 'safari15',
    minify: !process.env.TAURI_ENV_DEBUG ? 'esbuild' : false,
    sourcemap: !!process.env.TAURI_ENV_DEBUG,
  },
});
