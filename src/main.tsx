import './styles/index.css';
import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import { SelfModErrorBoundary } from './components/SelfModErrorBoundary';
import { KeelMotionProvider } from './components/motion/KeelMotionProvider';
import { installFrontendErrorCapture } from './lib/frontendErrorStore';
import { getDaemonRuntime } from './lib/transport';

if (!document.documentElement.dataset.theme) {
  document.documentElement.dataset.theme = 'geist';
  document.documentElement.style.colorScheme = 'light';
}

installFrontendErrorCapture();

// Kick off single-flight local `keeld` discovery before React mounts so early child effects
// share the same initialization promise instead of racing against embedded Tauri fallback.
void getDaemonRuntime().initialize().catch(() => {});

// Blanket desktop contextmenu guard: React handlers inside #root run first in bubble phase;
// anything unhandled anywhere in the document (menus, scrollbars, html/body, error screen)
// is prevented so native WKWebView "Reload / Inspect Element / AutoFill" never leaks.
if (typeof document !== 'undefined') {
  document.addEventListener('contextmenu', (ev) => {
    if (!ev.defaultPrevented) {
      ev.preventDefault();
    }
  });
}

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <KeelMotionProvider>
      <SelfModErrorBoundary>
        <App />
      </SelfModErrorBoundary>
    </KeelMotionProvider>
  </React.StrictMode>,
);
