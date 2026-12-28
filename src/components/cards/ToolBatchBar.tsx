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
    <div class="noise-bar">
      <div class="noise-head" onClick={() => setOpen((v) => !v)}>
        <span>
          {open() ? "▼" : "▶"} [{props.payload.label}]{" "}
          {props.payload.summary ?? `${props.payload.count} calls`}
          <Show when={props.payload.raw_ref}>
            <span style={{ color: "var(--sig-quota)", "margin-left": "6px" }}>
              [已外置日志]
            </span>
          </Show>
        </span>
        <span style={{ color: "var(--text-muted)" }}>
          {open() ? "点击收起" : "点击展开"}
        </span>
      </div>
      <Show when={open()}>
        <div class="noise-body">
          <For each={props.payload.items}>
            {(item) => (
              <div class="noise-line">
                <span>
                  <span class={item.status === "ok" ? "ok" : "err"}>
                    [{item.status.toUpperCase()}]
                  </span>{" "}
                  {item.tool} {item.summary}
                </span>
                <span>{item.duration_ms != null ? `${item.duration_ms}ms` : ""}</span>
              </div>
            )}
          </For>
          <Show when={props.payload.raw_ref}>
            <div style={{ "margin-top": "6px" }}>
              <Show
                when={blobContent() !== null}
                fallback={
                  <button
                    class="btn ghost"
                    disabled={loadingBlob()}
                    onClick={() => void loadFullLog()}
                  >
                    {loadingBlob() ? "读取中..." : "按需加载完整磁盘日志"}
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
