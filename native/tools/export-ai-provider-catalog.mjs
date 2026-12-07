// Run from the repository after updating the Pi SDK.
import { writeFileSync } from "node:fs";
import { builtinProviders } from "@earendil-works/pi-ai/providers/all";

const catalog = builtinProviders().map((provider) => {
  const models = provider.getModels();
  return {
    id: provider.id,
    name: provider.name,
    baseUrl: provider.baseUrl || models[0]?.baseUrl || undefined,
    models: models.map(({ id, name }) => ({ id, name })),
  };
}).sort((a, b) => a.name.localeCompare(b.name));

writeFileSync(
  new URL("../assets/ai-provider-catalog.json", import.meta.url),
  "[\n" + catalog.map((provider) => "  " + JSON.stringify(provider)).join(",\n") + "\n]\n",
);
