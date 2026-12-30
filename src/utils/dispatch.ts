export const SLASH_ITEMS = [
  {
    key: "bug",
    labelEn: "Bug Fix",
    labelZh: "修 Bug",
    descEn: "Reproduce, apply minimal fix, add regression test",
    descZh: "复现问题、最小化修复并补回归测试",
  },
  {
    key: "feat",
    labelEn: "Feature",
    labelZh: "新功能",
    descEn: "Follow module boundaries and self-test",
    descZh: "遵循模块边界并完成自测",
  },
  {
    key: "refactor",
    labelEn: "Refactor",
    labelZh: "重构",
    descEn: "Keep behavior equivalent in small steps",
    descZh: "小步重构并保持行为等价",
  },
  {
    key: "test",
    labelEn: "Tests",
    labelZh: "补测试",
    descEn: "Add or update unit tests only",
    descZh: "仅新增或更新单元测试",
  },
  {
    key: "plan",
    labelEn: "Plan First",
    labelZh: "先出计划",
    descEn: "Generate a reviewable multi-task plan before running",
    descZh: "执行前先生成可审核的多任务计划",
  },
] as const;

export function buildDispatchMessage(
  prompt: string,
  template: string | null,
  planMode: boolean,
): string {
  const body = template && !prompt.startsWith("/") ? `/${template} ${prompt}` : prompt;
  return planMode && !/^\/plan(?:\s|:|：)/.test(body) ? `/plan ${body}` : body;
}
