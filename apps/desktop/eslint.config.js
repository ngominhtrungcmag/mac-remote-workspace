import js from "@eslint/js";
import { defineConfig, globalIgnores } from "eslint/config";
import tseslint from "typescript-eslint";

export default defineConfig(globalIgnores([
  "dist/**",
  "src-tauri/target/**",
  "src-tauri/gen/**",
  "vite.config.js",
  "vite.config.d.ts",
]), {
  files: ["**/*.{js,jsx,ts,tsx}"],
  extends: [js.configs.recommended, tseslint.configs.recommended],
});
