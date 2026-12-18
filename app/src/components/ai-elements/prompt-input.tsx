import { useLayoutEffect, useRef, type ComponentProps } from "react";
import { InputGroupTextarea } from "@/components/ui/input-group";
import { cn } from "@/lib/utils";
import "./prompt-input.css";

/** Prompt Input composition from shadcn AI Elements, sized to its contents. */
export function PromptInputTextarea({ value, className, ...props }: ComponentProps<"textarea">) {
  const ref = useRef<HTMLTextAreaElement>(null);

  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    const resize = () => {
      // A hidden chat has no layout. ResizeObserver measures it when shown.
      if (!element.getClientRects().length) return;
      element.style.height = "auto";
      element.style.height = `${element.scrollHeight}px`;
    };
    resize();
    let width = element.clientWidth;
    let frame = 0;
    const observer = new ResizeObserver(() => {
      if (element.clientWidth === width) return;
      width = element.clientWidth;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(resize);
    });
    observer.observe(element);
    return () => { observer.disconnect(); cancelAnimationFrame(frame); };
  }, [value]);

  return <InputGroupTextarea {...props} ref={ref} value={value} className={cn("prompt-input-textarea", className)} />;
}
