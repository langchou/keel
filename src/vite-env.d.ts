/// <reference types="vite/client" />

declare const __KEEL_APP_VERSION__: string | undefined;

declare module '@lobehub/icons-static-svg/icons/*.svg' {
  const src: string;
  export default src;
}
