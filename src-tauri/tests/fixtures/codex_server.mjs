import fs from "node:fs";
import readline from "node:readline";
import assert from "node:assert/strict";

const send = (value) => console.log(JSON.stringify(value));
const threadId = "codex-t1";
const turnId = "turn-1";
const event = (method, fields) => send({method, params: {threadId, turnId, ...fields}});
const item = (fields) => event("item/completed", {item: fields});
const reply = (text) => item({type:"agentMessage", id:text, text, phase:"final_answer"});
const done = () => event("turn/completed", {turn:{id:turnId, status:"completed"}});
const command = (id, exitCode) => ({id, type:"commandExecution", command:"cargo test", exitCode, status:exitCode ? "failed" : "completed"});
const scenario = process.env.KERB_SCENARIO || process.argv[2];

for await (const line of readline.createInterface({input:process.stdin})) {
  const {id, method, params, result} = JSON.parse(line);
  if (method === "initialize") send({id,result:{}});
  if (method === "thread/start" || method === "thread/resume") {
    assert.equal(params.approvalPolicy,"untrusted");
    assert.ok(params.sandbox === "read-only" || params.sandbox === "workspace-write");
    assert.equal(params.approvalsReviewer,"user");
    const sbType = params.sandbox === "workspace-write" ? "workspaceWrite" : "readOnly";
    send({id,result:{thread:{id:threadId},approvalPolicy:"untrusted",approvalsReviewer:"user",sandbox:{type:sbType}}});
  }
  if (method === "turn/start") {
    send({id,result:{turn:{id:turnId}}});
    if (scenario === "breaker") {
      for (let i=0;i<3;i++) item(command(String(i),1));
    } else if (scenario === "guard") {
      const cmd = "psql -c \"SELECT * FROM orders\"";
      event("item/started",{item:{type:"commandExecution",id:"c1",command:cmd}});
      send({id:9,method:"item/commandExecution/requestApproval",params:{threadId,turnId,itemId:"c1",command:cmd}});
    } else if (scenario === "guard_twice") {
      const cmd = "psql -c \"SELECT * FROM orders\"";
      event("item/started",{item:{type:"commandExecution",id:"c1",command:cmd}});
      send({id:9,method:"item/commandExecution/requestApproval",params:{threadId,turnId,itemId:"c1",command:cmd}});
    } else if (scenario === "guard_exit") {
      const cmd = "psql -c \"SELECT * FROM orders\"";
      event("item/started",{item:{type:"commandExecution",id:"c1",command:cmd}});
      send({id:9,method:"item/commandExecution/requestApproval",params:{threadId,turnId,itemId:"c1",command:cmd}});
      process.exit(0);
    } else if (scenario === "guard_steer") {
      const cmd = "psql -c \"SELECT * FROM orders\"";
      event("item/started",{item:{type:"commandExecution",id:"c1",command:cmd}});
      send({id:9,method:"item/commandExecution/requestApproval",params:{threadId,turnId,itemId:"c1",command:cmd}});
    } else if (scenario === "auto_safe") {
      const cmd = "cargo test --lib";
      event("item/started",{item:{type:"commandExecution",id:"c1",command:cmd}});
      send({id:9,method:"item/commandExecution/requestApproval",params:{threadId,turnId,itemId:"c1",command:cmd}});
    } else if (scenario === "guard_allow_task") {
      const cmd = "rm -rf build-cache";
      event("item/started",{item:{type:"commandExecution",id:"c1",command:cmd}});
      send({id:9,method:"item/commandExecution/requestApproval",params:{threadId,turnId,itemId:"c1",command:cmd}});
    } else if (scenario === "multi_short") {
      for (let i = 0; i < 4; i++) {
        event("item/started", {item: command(`s${i}`, 0)});
        await new Promise((r) => setTimeout(r, 350));
        item(command(`s${i}`, 0));
      }
      reply("四条短命令全部完成");
      done();
    } else if (scenario === "turn_failed") {
      event("turn/completed", {turn:{id:turnId, status:"failed", error:{message:"boom"}}});
      process.exit(0);
    } else if (scenario === "truncated") {
      item(command("failed",1));
      process.exit(0);
    } else if (scenario === "partial") {
      reply("partial result");
      process.exit(0);
    } else if (scenario === "batches") {
      event("item/started",{item:command("c1",0)});
      item(command("c1",0));
      reply("第1批：已抽样 100 条订单确认字段口径。");
      reply("第2批：昨日核心订单量 12,480 单。");
      done();
    } else {
      if (scenario === "edit") fs.writeFileSync("b.txt","new-codex\n");
      if (scenario === "checkpoint") fs.writeFileSync("codex_cp.txt","cp-created\n");
      item(command("first",1));
      item(command("recovered",0));
      reply("已完成修改");
      done();
    }
  }
  if (method === "turn/steer") {
    fs.writeFileSync("steered", "yes");
    send({id, result:{}});
  }
  if (id === 9 && result) {
    if (scenario === "guard_twice" || scenario === "guard_allow_task") {
      if (result.decision === "accept") fs.writeFileSync("approved-1", "yes");
      item({...command("c1",0),status: result.decision === "accept" ? "completed" : "declined"});
      const cmd = scenario === "guard_allow_task" ? "rm -rf dist-cache" : "psql -c \"SELECT * FROM orders\"";
      event("item/started",{item:{type:"commandExecution",id:"c2",command:cmd}});
      send({id:10,method:"item/commandExecution/requestApproval",params:{threadId,turnId,itemId:"c2",command:cmd}});
    } else {
      if (result.decision === "accept") fs.writeFileSync("approved","yes");
      item({...command("c1",0),status: result.decision === "accept" ? "completed" : "declined"});
      reply("已处理");
      done();
    }
  }
  if (id === 10 && result) {
    if (result.decision === "accept") fs.writeFileSync("approved-2", "yes");
    item({...command("c2",0),status: result.decision === "accept" ? "completed" : "declined"});
    reply("已处理两次审批");
    done();
  }
}
