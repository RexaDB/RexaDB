import { defineConfig } from "@neon/config/v1";

export default defineConfig({
  auth: true,
  preview: {
    buckets: {
      avatars: { access: "private" },
    },
    // Functions are deployed separately with per-service environment variables.
  },
});
