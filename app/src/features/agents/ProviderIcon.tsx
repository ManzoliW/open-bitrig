import openaiDark from "@/assets/providers/openai-black.svg";
import openaiLight from "@/assets/providers/openai-white.svg";
import claude from "@/assets/providers/claude.svg";

/** Provider marks are decorative: the adjacent text names the provider. */
export function ProviderIcon({ provider }: { provider: "codex" | "claude" }) {
  return <span className="inline-flex size-5 shrink-0 items-center justify-center" aria-hidden="true">
    {provider === "claude" ? <img src={claude} alt="" className="size-4 dark:invert" /> : <>
      <img src={openaiDark} alt="" className="size-5 dark:hidden" />
      <img src={openaiLight} alt="" className="hidden size-5 dark:block" />
    </>}
  </span>;
}
