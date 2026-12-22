/**
 * Single build-time application version sourced from root `package.json` via Vite `define`.
 * Avoids scattered hardcoded version literals drifting across releases.
 */
export const APP_BUILD_VERSION: string =
  typeof __KEEL_APP_VERSION__ === 'string' && __KEEL_APP_VERSION__.trim()
    ? __KEEL_APP_VERSION__.trim()
    : '0.0.0';
