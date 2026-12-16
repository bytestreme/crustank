import { defineConfig } from "vite";

const address = { host: "127.0.0.1", port: 8080 };

export default defineConfig({
  server: { ...address, fs: { allow: ["..", "."] } },
  preview: address,
});
