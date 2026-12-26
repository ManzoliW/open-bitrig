import Markdown from "react-markdown";

/** An agent's message. Its text is untrusted: no HTML, no images, and only plain web links. */
export function ChatMarkdown({ text }: { text: string }) {
  return <div className="chat-markdown"><Markdown skipHtml disallowedElements={["img"]} components={{ a: ({ href, children }) => {
    // Accept only credential-free HTTP(S) links.
    try {
      const url = new URL(href ?? "");
      if ((url.protocol === "https:" || url.protocol === "http:") && !url.username && !url.password) {
        return <a href={url.href} target="_blank" rel="noopener noreferrer">{children}</a>;
      }
    } catch { /* Show text without making it a link. */ }
    return <span>{children}</span>;
  } }}>{text}</Markdown></div>;
}
