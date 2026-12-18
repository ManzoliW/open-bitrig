import { useState } from "react";
import { createRoot } from "react-dom/client";
import { Palette, type Command } from "../../src/features/palette/Palette";
import "../../src/styles.css";

const commands: Command[] = [{ id: "first", label: "First", children: [{ id: "second", label: "Second", children: [{ id: "leaf", label: "Leaf", run: () => {} }] }] }];
function Fixture() {
  const [open, setOpen] = useState(true);
  return <Palette open={open} commands={commands} onClose={() => setOpen(false)} />;
}
createRoot(document.getElementById("root")!).render(<Fixture />);
