import { expect, test } from "@playwright/test";
import { createServer, type ViteDevServer } from "vite";
let server: ViteDevServer;
let base: string;
test.beforeAll(async () => {
  server = await createServer({ root: process.cwd(), server: { port: 0, host: "127.0.0.1" } });
  await server.listen();
  const address = server.httpServer!.address();
  if (!address || typeof address === "string") throw new Error("No fixture server");
  base = `http://127.0.0.1:${address.port}`;
});
test.afterAll(async () => { await server?.close(); });

test("search selects only an advertised model and effort, and effort uses discrete steps", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("button", { name: "Model", exact: true })).toContainText("Fixture model");
  await page.getByRole("button", { name: "Model", exact: true }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  const modelInput = picker.getByRole("combobox", { name: "Choose a model" });
  await expect(modelInput).toHaveAttribute("placeholder", "Fixture model");
  await expect(picker).toBeFocused();
  await expect(modelInput).not.toBeFocused();
  await expect(modelInput).toHaveValue("");
  await expect(picker.getByRole("option", { name: /Fixture model B/ })).toBeVisible();
  await expect(picker.getByRole("option", { name: /Claude Opus/ })).toBeVisible();
  await page.keyboard.type("model b hi");
  await expect(modelInput).toHaveValue("model b hi");
  await expect(modelInput).toBeFocused();
  await expect(picker.getByRole("option", { name: /Fixture model B.*High/ })).toHaveCount(1);
  await picker.getByRole("option", { name: /Fixture model B.*High/ }).click();
  await expect(picker).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Model", exact: true })).toContainText("Fixture model B");
  await expect(page.getByRole("button", { name: "Model", exact: true })).toBeFocused();
  await expect(page.getByRole("button", { name: "Reasoning effort", exact: true })).toContainText("High");
  await page.getByRole("button", { name: "Reasoning effort", exact: true }).click();
  const effort = page.getByRole("dialog", { name: "Choose reasoning effort" });
  const slider = effort.getByRole("slider", { name: "Reasoning effort level" });
  await expect(slider).toHaveAttribute("aria-valuetext", "High");
  await slider.focus();
  await page.keyboard.press("Home");
  await expect(slider).toHaveAttribute("aria-valuetext", "Low");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: "Reasoning effort", exact: true })).toContainText("Low");
  await expect(page.getByRole("button", { name: "Reasoning effort", exact: true })).toBeFocused();
  await page.getByRole("button", { name: "Reasoning effort", exact: true }).click();
  await expect(effort.getByRole("combobox")).toHaveCount(0);
  await effort.getByRole("slider").focus();
  await page.keyboard.press("End");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: "Reasoning effort", exact: true })).toContainText("High");
});

test("escape dismisses the picker without changing the model", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const button = page.getByRole("button", { name: "Model", exact: true });
  await expect(button).toContainText("Fixture model");
  await button.click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await picker.getByRole("combobox", { name: "Choose a model" }).fill("opus high");
  await expect(picker.getByText("No matching models or supported effort levels.")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(picker).toHaveCount(0);
  await expect(button).toContainText("Fixture model");
  await expect(button).toBeFocused();
  await button.click();
  await expect(picker).toBeFocused();
  await expect(picker.getByRole("combobox", { name: "Choose a model" })).toHaveValue("");
  await expect(picker.getByRole("option", { name: /Claude Opus/ })).toBeVisible();
  await page.keyboard.press("Tab");
  await expect(picker.getByRole("combobox", { name: "Choose a model" })).toBeFocused();
  await page.keyboard.press("Escape");
});

test("model choices remain navigable with the arrow keys", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const model = page.getByRole("button", { name: "Model", exact: true });
  await model.click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  const search = picker.getByRole("combobox", { name: "Choose a model" });
  await expect(picker).toBeFocused();
  await expect(search).not.toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(picker.getByRole("option", { name: /Fixture model B/ })).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(picker).toHaveCount(0);
  await expect(model).toContainText("Fixture model B");
  await expect(model).toBeFocused();
});

test("adjusting the selected model's effort keeps the model picker open", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const model = page.getByRole("button", { name: "Model", exact: true });
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await model.click();
  await picker.getByRole("combobox", { name: "Choose a model" }).fill("Fixture model B");
  await picker.getByRole("option", { name: /Fixture model B/ }).click();
  await expect(model).toContainText("Fixture model B");
  await model.click();
  const slider = picker.getByRole("slider", { name: "Current model reasoning effort" });
  await expect(slider).toHaveAttribute("aria-valuetext", "Low");
  await slider.focus();
  await page.keyboard.press("End");
  await expect(slider).toHaveAttribute("aria-valuetext", "High");
  await expect(picker).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(model).toContainText("Fixture model B");
  await expect(page.getByRole("button", { name: "Reasoning effort" })).toContainText("High");
});

test("conversation mode is selectable with the keyboard without a search field", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const button = page.getByRole("button", { name: "Conversation mode" });
  await button.click();
  const picker = page.getByRole("dialog", { name: "Choose conversation mode" });
  await expect(picker.getByRole("combobox")).toHaveCount(0);
  await expect(picker.getByRole("button", { name: /^Build/ })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(picker.getByRole("button", { name: /^Plan/ })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(picker).toHaveCount(0);
  await expect(button).toContainText("Plan");
  await expect(button).toBeFocused();
});

test("models have no default badge, and effort can still be reset", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Model", exact: true }).click();
  const modelPicker = page.getByRole("dialog", { name: "Choose a model" });
  await expect(modelPicker.getByText("Type to choose", { exact: false })).toHaveCount(0);
  await expect(modelPicker.getByText("(default)", { exact: false })).toHaveCount(0);
  await expect(modelPicker.getByRole("option", { name: /Fixture model B/ }).getByText("(default)")).toHaveCount(0);
  await modelPicker.getByRole("option", { name: /Fixture model B/ }).click();
  await page.getByRole("button", { name: "Model", exact: true }).click();
  await expect(modelPicker.locator(".model-picker-current").getByText("(default)")).toHaveCount(0);
  await expect(modelPicker.getByRole("option", { name: "Fixture model", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Reasoning effort" }).click();
  const effort = page.getByRole("dialog", { name: "Choose reasoning effort" });
  const reset = effort.getByRole("button", { name: "Use default effort (Low)" });
  const slider = effort.getByRole("slider", { name: "Reasoning effort level" });
  await expect(effort.getByText("(default)")).toHaveCount(0);
  await expect(reset).toHaveCount(0);
  await slider.press("End");
  await expect(slider).toHaveAttribute("aria-valuetext", "High");
  await expect(reset).toBeVisible();
  await reset.click();
  await expect(slider).toHaveAttribute("aria-valuetext", "Low");
  await expect(reset).toHaveCount(0);
});

test("a fallback model is not labelled as default if the provider does not supply one", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html?fixtureNoDefault`);
  const model = page.getByRole("button", { name: "Model", exact: true });
  await expect(model).toContainText("Fixture model");
  await model.click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await expect(picker.getByText("(default)")).toHaveCount(0);
});

test("primary labels share typography across model, effort, mode and project selectors", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const typography = (selector: import("@playwright/test").Locator) => selector.evaluate(element => {
    const css = getComputedStyle(element);
    return { family: css.fontFamily, size: css.fontSize, weight: css.fontWeight, lineHeight: css.lineHeight };
  });
  const model = page.getByRole("button", { name: "Model", exact: true });
  await model.click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  const option = picker.getByRole("option", { name: /Fixture model B/ });
  const expected = await typography(option.locator(".model-picker-name"));
  expect(await typography(picker.getByRole("combobox", { name: "Choose a model" }))).toEqual(expected);
  await option.click();
  await page.getByRole("button", { name: "Reasoning effort" }).click();
  const effort = page.getByRole("dialog", { name: "Choose reasoning effort" });
  expect(await typography(effort.getByText("Fixture model B", { exact: true }))).toEqual(expected);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Conversation mode" }).click();
  const mode = page.getByRole("dialog", { name: "Choose conversation mode" });
  expect(await typography(mode.getByRole("button", { name: /^Build/ }).locator("span").first())).toEqual(expected);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Choose a project" }).click();
  const project = page.getByRole("dialog", { name: "Choose a project" });
  expect(await typography(project.getByRole("button", { name: "New project" }).locator("span"))).toEqual(expected);
});

test("the floating model selector follows the composer with panels open and on a smaller window", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1500, height: 850 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();

  const composer = page.locator(".home-form");
  const model = page.getByRole("button", { name: "Model", exact: true });
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  for (const viewport of [{ width: 1500, height: 850 }, { width: 900, height: 600 }]) {
    await page.setViewportSize(viewport);
    await expect(model).toBeVisible();
    await model.click();
    await expect(picker).toBeFocused();
    await expect(picker.getByRole("combobox", { name: "Choose a model" })).not.toBeFocused();
    // The panels, the composer and the selector settle after the resize.
    await expect.poll(async () => {
      const [composerBox, currentPicker] = await Promise.all([composer.boundingBox(), picker.boundingBox()]);
      if (!composerBox || !currentPicker) return Infinity;
      return Math.abs(currentPicker.x - composerBox.x);
    }).toBeLessThan(20);
    const pickerBox = await picker.boundingBox();
    if (!pickerBox) throw new Error("Missing selector geometry");
    expect(pickerBox.x).toBeGreaterThanOrEqual(0);
    expect(pickerBox.x + pickerBox.width).toBeLessThanOrEqual(viewport.width);
    expect(pickerBox.y).toBeGreaterThanOrEqual(0);
    expect(pickerBox.y + pickerBox.height).toBeLessThanOrEqual(viewport.height);
    const surface = await picker.evaluate(element => {
      const css = getComputedStyle(element);
      return { background: css.backgroundColor, border: css.borderTopWidth, shadow: css.boxShadow };
    });
    expect(surface.background).toBe("rgba(0, 0, 0, 0)");
    expect(surface.border).toBe("0px");
    expect(surface.shadow).toBe("none");
    await expect(picker.locator('[data-slot="command"]')).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
    if (viewport.width === 1500) {
      await page.setViewportSize({ width: 1200, height: 700 });
      await expect.poll(async () => {
        const [currentComposer, currentPicker] = await Promise.all([composer.boundingBox(), picker.boundingBox()]);
        if (!currentComposer || !currentPicker) return Infinity;
        return Math.abs(currentComposer.x - currentPicker.x);
      }).toBeLessThan(20);
    }
    await page.keyboard.press("Escape");
    await expect(model).toBeFocused();
  }
});


test("model choices use the available height and scroll only when necessary", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 1000 });
  await page.goto(`${base}/e2e/fixtures/visual.html?fixtureExtraModels=14`);
  const model = page.getByRole("button", { name: "Model", exact: true });
  await model.click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  const input = picker.getByRole("combobox", { name: "Choose a model" });
  await input.fill("Extra model");
  await expect(picker.getByRole("option")).toHaveCount(14);
  const list = picker.getByRole("listbox");
  const sizes = () => list.evaluate(element => ({ client: element.clientHeight, scroll: element.scrollHeight, top: element.getBoundingClientRect().top }));
  await expect.poll(async () => { const size = await sizes(); return size.scroll - size.client; }).toBeLessThanOrEqual(1);
  expect((await sizes()).top).toBeGreaterThanOrEqual(0);
  await page.setViewportSize({ width: 1200, height: 450 });
  await expect.poll(async () => { const size = await sizes(); return size.scroll - size.client; }).toBeGreaterThan(10);
  await expect.poll(async () => (await sizes()).top).toBeGreaterThanOrEqual(0);
  await input.press("End");
  await expect(picker.getByRole("option", { name: "Extra model 14" })).toHaveAttribute("aria-selected", "true");
  await expect.poll(() => list.evaluate(element => element.scrollTop)).toBeGreaterThan(0);
  await input.press("Enter");
  await expect(model).toContainText("Extra model 14");
});
