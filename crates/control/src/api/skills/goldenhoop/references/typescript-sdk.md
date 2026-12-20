# TypeScript SDK

Node.js 客户端使用与部署相匹配的 @goldenhoop/client。使用可信系统证书，必要时在 Node 启动前配置 NODE_EXTRA_CA_CERTS。

```ts
import {Client} from "@goldenhoop/client";
const client = new Client(process.env.GOLDENHOOP_ENDPOINT!, process.env.GOLDENHOOP_API_TOKEN!);
const tasks = await client.capabilities();
await client.withEnvironment("nodejs", async box => {
  const output = await client.run(box.id, {argv:["node", "--version"]});
  if (output.execution.exit_code !== 0) throw Error("task failed");
});
```

需要保留环境时调用 createEnvironment(name, key)。检查状态后使用 uploadResumable、downloadFile、createSession、sessionControl、sessionEvents。新任务需要独立幂等键。原有目标使用 sandbox(id) 或 connect(workspaceId)，不要当作临时资源销毁。

`withEnvironment` 为本次临时任务生成独立请求键，等待启动失败时也会尝试确认回收。需要保留实例时用 `createEnvironment`，遇到 `SandboxObservationError` 后使用 `sandboxId`、`operationId` 和原键查询。清理未确认时检查 `AggregateError.errors`。

## 统一沙箱

```ts
const binding = await client.launchSandbox({environment:"nodejs", persistence:"files"}, launchKey);
const current = await client.sandboxBinding(binding.id);
if (current.state === "running" && current.sandbox_id && current.sandbox_id === binding.sandbox_id) {
  const sandbox = await client.sandbox(current.sandbox_id);
}
```

从 sandboxInventory 读取设置版本，按需用 `await client.setSandboxVariables(current, {MODE:"test"}, revision)` 更新。保存时用 `await client.sandboxAction(current, "save")`。重试申请时复用 launchKey。

使用配对凭据时，调用 `const current = await client.agentConnect(logicalId)`。确认 binding 后运行命令，再用 `await client.agentSave(current, requestKey)` 保存版本。保留原请求键以便网络中断后核对。

QEMU 模板从 `await client.sandboxCatalog()` 读取。已有镜像版本 UUID 时，用 `await client.launchQemu(versionId, {desktop:true,persistence:"temporary"},key)`，核对返回的环境、ID 和 generation。
