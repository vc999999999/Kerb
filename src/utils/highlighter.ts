import type { HighlighterCore } from "shiki/core";

let highlighterPromise: Promise<HighlighterCore> | null = null;

async function getHighlighter(): Promise<HighlighterCore | null> {
  if (!highlighterPromise) {
    highlighterPromise = (async () => {
      const { createHighlighterCore } = await import("shiki/core");
      const { createJavaScriptRegexEngine } = await import("shiki/engine/javascript");
      const [
        themeDark,
        themeLight,
        langTs,
        langJs,
        langRust,
        langPy,
        langJson,
        langCss,
        langHtml,
        langBash,
        langMd,
      ] = await Promise.all([
        import("shiki/themes/vitesse-dark.mjs"),
        import("shiki/themes/vitesse-light.mjs"),
        import("shiki/langs/typescript.mjs"),
        import("shiki/langs/javascript.mjs"),
        import("shiki/langs/rust.mjs"),
        import("shiki/langs/python.mjs"),
        import("shiki/langs/json.mjs"),
        import("shiki/langs/css.mjs"),
        import("shiki/langs/html.mjs"),
        import("shiki/langs/bash.mjs"),
        import("shiki/langs/markdown.mjs"),
      ]);
      return createHighlighterCore({
        themes: [themeDark.default, themeLight.default],
        langs: [
          langTs.default,
          langJs.default,
          langRust.default,
          langPy.default,
          langJson.default,
          langCss.default,
          langHtml.default,
          langBash.default,
          langMd.default,
        ],
        engine: createJavaScriptRegexEngine(),
      });
    })();
  }
  try {
    return await highlighterPromise;
  } catch {
    return null;
  }
}

export function detectLangFromPath(filePath: string): string | null {
  const lower = filePath.toLowerCase();
  if (lower.endsWith(".ts") || lower.endsWith(".tsx")) return "typescript";
  if (lower.endsWith(".js") || lower.endsWith(".jsx") || lower.endsWith(".mjs")) return "javascript";
  if (lower.endsWith(".rs")) return "rust";
  if (lower.endsWith(".py")) return "python";
  if (lower.endsWith(".json") || lower.endsWith(".jsonc")) return "json";
  if (lower.endsWith(".css")) return "css";
  if (lower.endsWith(".html")) return "html";
  if (lower.endsWith(".sh") || lower.endsWith(".zsh")) return "bash";
  if (lower.endsWith(".md")) return "markdown";
  return null;
}

export async function highlightDiffLine(
  text: string,
  lang: string | null,
  theme: "carbon" | "paper",
): Promise<string | null> {
  if (!lang || text.length > 500) return null;
  const hl = await getHighlighter();
  if (!hl) return null;
  try {
    const shikiTheme = theme === "paper" ? "vitesse-light" : "vitesse-dark";
    const result = hl.codeToTokens(text, { lang, theme: shikiTheme });
    const line = result.tokens[0];
    if (!line) return null;
    return line
      .map((tok) => {
        const escaped = tok.content
          .replace(/&/g, "&amp;")
          .replace(/</g, "&lt;")
          .replace(/>/g, "&gt;");
        return tok.color
          ? `<span style="color:${tok.color}">${escaped}</span>`
          : escaped;
      })
      .join("");
  } catch {
    return null;
  }
}
