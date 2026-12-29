// Kerb local agent plugin for Magpie.
// Writes Kerb's dedicated gateway connection to ~/.kerb/magpie.json without
// touching ~/.codex or any other agent's configuration.
export const agent = {
  id: "kerb",
  name: "Kerb",
  icon: "data:image/svg+xml;base64,PHN2ZyB3aWR0aD0iMzIiIGhlaWdodD0iMzIiIHZpZXdCb3g9IjAgMCAzMiAzMiIgZmlsbD0ibm9uZSIgeG1sbnM9Imh0dHA6Ly93d3cudzMub3JnLzIwMDAvc3ZnIj4KPHN0eWxlPgogIC5iZyB7IGZpbGw6ICMxMTE4Mjc7IH0KICAuZmYgeyBmaWxsOiAjRjNGNEY2OyB9CiAgQG1lZGlhIChwcmVmZXJzLWNvbG9yLXNjaGVtZTogZGFyaykgewogICAgLmJnIHsgZmlsbDogI0YzRjRGNjsgfQogICAgLmZmIHsgZmlsbDogIzExMTgyNzsgfQogIH0KPC9zdHlsZT4KPHJlY3QgY2xhc3M9ImJnIiB3aWR0aD0iMzIiIGhlaWdodD0iMzIiIHJ4PSI4Ii8+CjxwYXRoIGNsYXNzPSJmZiIgZD0iTTEwIDhIMTRWMTRMMjAgOEgyNC41TDE3IDE1LjVMMjUgMjRIMjAuNUwxNCAxN1YyNEgxMFY4WiIvPgo8L3N2Zz4=",
  dir: "~/.kerb",
  config: "~/.kerb/magpie.json",
  format: "json",
  model: "model",
  effort: true,
  ua: ["kerb"],
  notice: "请在 Kerb 主控中确认模型已生效；断开后将回退到本地规则模式。",
}

export function connect({ gateway, model }) {
  return {
    version: 1,
    baseUrl: gateway.v1,
    apiKey: gateway.key,
    contextWindow: model.context > 0 ? model.context : null,
  }
}
