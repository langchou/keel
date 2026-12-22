import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

const accountApiTarget = process.env.KEEL_ACCOUNT_PROXY_TARGET || 'http://127.0.0.1:8791';

export default defineConfig({
  plugins: [react()],
  server: {
    port: 5174,
    host: '127.0.0.1',
    proxy: {
      '/api': {
        target: accountApiTarget,
        changeOrigin: true,
        secure: false,
      },
      '/healthz': {
        target: accountApiTarget,
        changeOrigin: true,
        secure: false,
      },
    },
  },
  build: {
    outDir: 'dist',
    sourcemap: false,
    emptyOutDir: true,
  },
});
