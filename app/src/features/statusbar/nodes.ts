// Words for a paired node's link.

import type { NodeLink } from "../../proto/NodeLink";

export function linkText(link: NodeLink): string {
  switch (link.state) {
    case "connected":
      return "connected";
    case "connecting":
      return "connecting…";
    case "offline":
      return link.error ? `offline: ${link.error}` : "offline";
  }
}
