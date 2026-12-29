import { createSignal, For, Show } from "solid-js";
import { kerbApi } from "../../api/kerb";
import type { ToolCallBatchPayload } from "../../types/protocol";

export function ToolBatchBar(props: { payload: ToolCallBatchPayload }) {
  const [open, setOpen] = createSignal(false);
  const [blobContent, setBlobContent] = createSignal<string | null>(null);
  const [loadingBlob, setLoadingBlob] = createSignal(false);

  const loadFullLog = async () => {
    if (!props.payload.raw_ref || loadingBlob()) return;
    setLoadingBlob(true);
    try {
      const content = await kerbApi.readEventBlob(props.payload.raw_ref);
      setBlobContent(content);
    } catch (err) {
      setBlobContent(`读取失败: ${err instanceof Error ? err.message : String(err)}`);
    } finally {
      setLoadingBlob(false);
    }
  };

  return (
    <div class="tool-disclosure">
      <button
        type="button"
        class="tool-chip"
        aria-expanded={open()}
        onClick={() => setOpen((v) => !v)}
      >
        <span class="tool-chevron">{open() ? "▾" : "▸"}</span>
        <span>{props.payload.count} 次工具调用</span>
        <Show when={props.payload.duration_ms > 0}>
          <span class="tool-meta">
            {(props.payload.duration_ms / 1000).toFixed(1)}s
          </span>
        </Show>
        <Show when={props.payload.raw_ref}>
          <span class="tool-meta-warn">已外置</span>
        </Show>
      </button>

      <Show when={open()}>
        <div class="tool-disclosure-body">
          <For each={props.payload.items}>
            {(item) => (
              <div class="noise-line">
                <span>
                  <span class={item.status === "ok" ? "ok" : "err"}>
                    {item.status === "ok" ? "✓" : "×"}
                  </span>{" "}
                  {item.tool} {item.summary}
                </span>
                <span class="tool-line-dur">
                  {item.duration_ms != null ? `${item.duration_ms}ms` : ""}
                </span>
              </div>
            )}
          </For>
          <Show when={props.payload.raw_ref}>
            <div style={{ "margin-top": "6px" }}>
              <Show
                when={blobContent() !== null}
                fallback={
                  <button
                    class="btn ghost sm"
                    disabled={loadingBlob()}
                    onClick={() => void loadFullLog()}
                  >
                    {loadingBlob() ? "读取中…" : "加载完整日志"}
                  </button>
                }
              >
                <pre class="code-box" style={{ "max-height": "220px", overflow: "auto" }}>
                  {blobContent()}
                </pre>
              </Show>
            </div>
          </Show>
        </div>
      </Show>
    </div>
  );
}
