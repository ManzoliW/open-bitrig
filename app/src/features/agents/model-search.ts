import type { AvailableModel } from "./ModelControls";

export type ModelChoice = { model: AvailableModel; effort?: string };

/** Search provider-advertised models and efforts without guessing a selection. */
export function searchModels(models: AvailableModel[], query: string): ModelChoice[] {
  const tokens = query.toLowerCase().trim().split(/\s+/).filter(Boolean);
  return models.flatMap(model => {
    const name = `${model.display_name} ${model.id}`.toLowerCase();
    if (tokens.every(token => name.includes(token))) return [{ model }];
    return (model.supported_reasoning_efforts ?? [])
      .filter(effort => tokens.every(token => `${name} ${effort.toLowerCase()}`.includes(token)))
      .map(effort => ({ model, effort }));
  });
}
