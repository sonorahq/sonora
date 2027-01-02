import { defineConfig } from "vite";
import solid from "vite-plugin-solid";

// `tauri android dev` names the address a phone on the network reaches this computer by.
const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  define: { __VERSION__: JSON.stringify(process.env.npm_package_version) },
  plugins: [solid()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
    // The fonts, icons, themes and translations are the desktop's own.
    fs: { allow: [".."] },
    watch: { ignored: ["**/src-tauri/**"] },
  },
  // The oldest web view a phone on Android 8 is offered today.
  build: { target: "chrome111", assetsInlineLimit: 0 },
});
