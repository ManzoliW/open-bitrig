import { describe, expect, it } from "vitest";
import { searchModels } from "./model-search";

const models = [
  { id: "astra-6", display_name: "Astra 6", supported_reasoning_efforts: ["low", "medium"] },
  { id: "astra-6.3", display_name: "Astra 6.3", supported_reasoning_efforts: ["medium", "high"] },
  { id: "claude:opus", display_name: "Claude Opus" },
];

describe("model and effort search", () => {
  it("returns individual models when searching a model name", () => {
    expect(searchModels(models, "Astra").map(result => result.model.id)).toEqual(["astra-6", "astra-6.3"]);
  });
  it("offers only advertised model and effort combinations", () => {
    expect(searchModels(models, "astra med")).toEqual([
      { model: models[0], effort: "medium" }, { model: models[1], effort: "medium" },
    ]);
    expect(searchModels(models, "opus high")).toEqual([]);
    expect(searchModels(models, "astra high")).toEqual([{ model: models[1], effort: "high" }]);
  });
  it("accepts terms in either order and preserves explicit selection", () => {
    expect(searchModels(models, "HIGH astra")).toEqual([{ model: models[1], effort: "high" }]);
  });
});
